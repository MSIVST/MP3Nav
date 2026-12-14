"""Run one ARM1176 MP3 benchmark build (build_bench.py) under Unicorn on a set of MP3 files.

Per file: instructions to initialise the decoder; instructions per call (one frame each); peak stack
(painted stack, measured from bench_main's SP before the first decoder call, so it includes the
adapter's frames); heap (bump allocator: everything the decoder allocates); the 16-bit PCM, compared
with FFmpeg's floating-point decoder (mp3float/mp2float/mp1float) after aligning the two outputs
(the decoders differ in how they treat a Xing/LAME frame and the first reservoir-starved frame).

Counting: a Python block hook adds the size of every executed translation block (ARM state only:
build_bench.py fails no build on Thumb code, but reports it; size / 4 = instructions). These are
instruction counts on the CPU model UC_CPU_ARM_1176, not ARM1176 cycles: multiplies, loads with
interlocks and taken branches cost more than one cycle on the real core.

Check run (--check): the first 4 KB of two files, with a per-instruction hook (must give the same
count as the block hook) and a hook on every memory access (unaligned halfword/word accesses are
listed: they would fault on a unit with SCTLR.A set).

Stream runs (plan 3; VARIANT is a <variant>_stream or _stream_thumb build of build_arm.py):
  --stream     mp3nav_open_memory (mem = mp3nav_memsize(8192) bytes), then mp3nav_read(1152) to the end
  --seek T,..  after the read to the end (if --stream) or straight after open: mp3nav_seek to each
               target in turn (samples), then 4 reads
  --onstack    open, read and seek through the _onstack variants on a private 4,096-word stack
               (with a memory read/seek/tell callback source instead of open_memory)
Per call (open, read, seek): instructions, peak stack, and the skipped-frame count after it. The
stack is painted: the main stack is measured from stream_main's SP (so it is the library's frames),
the private stack of --onstack from its top, both repainted after every call, so each call has its
own peak. The PCM is kept as a SHA-256 per run and per seek, for gates.py to compare with the host's
stream_dump. --check adds the per-instruction and per-access hooks, as for the frame runs.

usage: python -P run_bench.py MANIFEST VARIANT OUT_JSON FILE... [--check] [--stream] [--seek T,..] [--onstack]
"""
import hashlib, json, pathlib, struct, subprocess, sys

import numpy as np
from unicorn import (UC_ARCH_ARM, UC_HOOK_BLOCK, UC_HOOK_CODE, UC_HOOK_MEM_INVALID, UC_HOOK_MEM_READ,
                     UC_HOOK_MEM_WRITE, UC_MODE_ARM, UC_PROT_ALL, UC_PROT_EXEC, UC_PROT_READ, Uc, UcError)
from unicorn.arm_const import (UC_ARM_REG_C1_C0_2, UC_ARM_REG_CPSR, UC_ARM_REG_FPEXC, UC_ARM_REG_PC,
                               UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_CPU_ARM_1176)

CTX, IN, OUT = 0x00F00000, 0x01000000, 0x04000000
REGIONS = [(0x00100000, 0x100000, UC_PROT_READ | UC_PROT_EXEC),   # ROM: text, rodata
           (0x00200000, 0x100000, UC_PROT_ALL),                    # RAM: data (Helix runs code here), bss
           (0x00400000, 0x100000, UC_PROT_ALL),                    # heap
           (0x00800000, 0x100000, UC_PROT_ALL),                    # stack
           (CTX, 0x1000, UC_PROT_ALL)]
PAINT = 0xDEADBEEF
FLUSH_EVERY = 200          # calls between translation-cache flushes (Unicorn 2.1.4 JIT fault workaround)
CTX_FMT = '<12I'           # struct bench_ctx
TIMEOUT_US = 3600 * 1000000
STREAM_CTX_FMT = '<27I'    # struct stream_ctx (bench.h), at CTX + 0x100
MARK_BEGIN, MARK_OPEN, MARK_READ, MARK_SEEK = 0, 1, 2, 3
MARK_NAMES = {MARK_OPEN: 'open', MARK_READ: 'read', MARK_SEEK: 'seek'}
STACK_WINDOW = 0x4000      # bytes below stream_main's SP that are painted and measured after each call
PRIV_BYTES = 4 * 4096      # STREAM_PRIV_WORDS


def page(n):
    return (n + 0xFFF) & ~0xFFF


def load_segments(elf):
    b = pathlib.Path(elf).read_bytes()
    phoff, = struct.unpack_from('<I', b, 0x1C)
    phentsize, phnum = struct.unpack_from('<HH', b, 0x2A)
    segs = []
    for i in range(phnum):
        p_type, off, vaddr, _, filesz, memsz, _, _ = struct.unpack_from('<8I', b, phoff + i * phentsize)
        if p_type == 1 and memsz:
            segs.append((vaddr, b[off:off + filesz]))
    return segs


def run(m, mp3, check=False, dump_at=None):
    s = m['syms']
    out_cap = 48000 * 2 * 120                                  # shorts: 2 minutes of 48 kHz stereo
    uc = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    uc.ctl_set_cpu_model(UC_CPU_ARM_1176)
    for base, size, prot in REGIONS:
        uc.mem_map(base, size, prot)
    uc.mem_map(IN, page(len(mp3) + 16))
    uc.mem_map(OUT, page(out_cap * 2))
    for vaddr, data in load_segments(m['elf']):
        uc.mem_write(vaddr, data)
    stack_lo, stack_hi = s['__stack_bottom'], s['__stack_top']
    uc.mem_write(stack_lo, struct.pack('<I', PAINT) * ((stack_hi - stack_lo) // 4))
    uc.mem_write(IN, mp3)
    uc.mem_write(CTX, struct.pack(CTX_FMT, IN, len(mp3), OUT, out_cap, 0, 0, 0, 0, 0, 0, 0, 0))
    uc.reg_write(UC_ARM_REG_C1_C0_2, uc.reg_read(UC_ARM_REG_C1_C0_2) | (0xF << 20))   # cp10/cp11 access
    uc.reg_write(UC_ARM_REG_FPEXC, 0x40000000)                                         # VFP enabled
    uc.reg_write(UC_ARM_REG_CPSR, 0x1DF)                                               # System, ARM, IRQ/FIQ off

    cnt = [0]
    marks = []                    # (call id, instructions so far, ctx.samples so far)
    stop = [False]
    faults = []

    def on_block(u, addr, size, d):
        cnt[0] += size >> 2

    def on_mark(u, addr, size, d):
        n = u.reg_read(UC_ARM_REG_R0)
        if marks and marks[-1][0] == n:
            return                                             # re-entered after a flush stop
        marks.append((n, cnt[0], struct.unpack('<I', u.mem_read(CTX + 28, 4))[0]))
        if len(marks) % FLUSH_EVERY == 0:
            stop[0] = True
            u.emu_stop()

    uc.hook_add(UC_HOOK_BLOCK, on_block)
    uc.hook_add(UC_HOOK_CODE, on_mark, begin=s['bench_mark'], end=s['bench_mark'])
    uc.hook_add(UC_HOOK_MEM_INVALID, lambda u, a, addr, size, v, d: faults.append((a, hex(addr), size)) and False)
    icount, unaligned = [0], []
    if check:
        if check is True:  # full --check (gates): per-instruction count vs block count
            def on_insn(u, addr, size, d):
                icount[0] += 1
            uc.hook_add(UC_HOOK_CODE, on_insn)
        # check='unaligned' (the replay) keeps only the access hook below: the
        # per-instruction hook above costs ~25x and counts what the block hook already does.

        def on_access(u, a, addr, size, v, d):
            if (size in (2, 4) and addr % size) or (size == 8 and addr % 4):
                if len(unaligned) < 20:
                    unaligned.append((hex(u.reg_read(UC_ARM_REG_PC)), hex(addr), size))
        uc.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, on_access)

    pc = s['_start']
    while True:
        try:
            uc.emu_start(pc, s['bench_done'], timeout=TIMEOUT_US)
        except UcError as e:
            return {'error': f'{e} at pc={uc.reg_read(UC_ARM_REG_PC):#x} faults={faults[:3]}'}
        pc = uc.reg_read(UC_ARM_REG_PC)
        if pc == s['bench_done']:
            break
        if not stop[0]:
            return {'error': f'stopped at pc={pc:#x} (timeout?) after {cnt[0]} instructions'}
        stop[0] = False
        uc.ctl_flush_tb()

    (_, _, _, _, rc, frames, empty, samples, ch, rate, heap_peak, sp_main) = struct.unpack(
        CTX_FMT, uc.mem_read(CTX, 48))
    rc = rc - (1 << 32) if rc & 0x80000000 else rc
    words = np.frombuffer(bytes(uc.mem_read(stack_lo, stack_hi - stack_lo)), dtype='<u4')
    touched = int(np.argmax(words != PAINT)) if (words != PAINT).any() else len(words)
    pcm = np.frombuffer(bytes(uc.mem_read(OUT, samples * 2)), dtype='<i2')
    dump = None
    if dump_at is not None:                                    # adapt_mp3nav_dump.c: word 0 = words
        n = struct.unpack('<I', uc.mem_read(dump_at, 4))[0]
        dump = np.frombuffer(bytes(uc.mem_read(dump_at, 4 * n)), dtype='<i4')
    calls = []
    for i in range(1, len(marks)):
        n_after = marks[i + 1][2] if i + 1 < len(marks) else samples
        calls.append((marks[i][1] - marks[i - 1][1], n_after - marks[i][2]))
    return {'rc': rc, 'frames': frames, 'empty': empty, 'samples': samples, 'channels': ch, 'rate': rate,
            'heap': heap_peak, 'stack': sp_main - (stack_lo + 4 * touched), 'init': marks[0][1] if marks else 0,
            'calls': calls, 'total': cnt[0], 'pcm': pcm, 'faults': faults, 'icount': icount[0],
            'unaligned': unaligned, 'dump': dump}


def signed(v):
    return v - (1 << 32) if v & 0x80000000 else v


def painted_depth(uc, lo, size, top):
    """Bytes of [lo, lo + size) that were used (from `top` down to the lowest non-paint word), then
    repainted."""
    words = np.frombuffer(bytes(uc.mem_read(lo, size)), dtype='<u4')
    dirty = words != PAINT
    touched = int(np.argmax(dirty)) if dirty.any() else len(words)
    uc.mem_write(lo, struct.pack('<I', PAINT) * len(words))
    return top - (lo + 4 * touched)


def run_stream(m, mp3, full, seeks, onstack, check=False, window=8192, forward=False):
    """One stream run (adapt_stream_api.c); see the module docstring."""
    s = m['syms']
    out_cap = 48000 * 2 * 120
    uc = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    uc.ctl_set_cpu_model(UC_CPU_ARM_1176)
    for base, size, prot in REGIONS:
        uc.mem_map(base, size, prot)
    uc.mem_map(IN, page(len(mp3) + 16))
    uc.mem_map(OUT, page(out_cap * 2))
    for vaddr, data in load_segments(m['elf']):
        uc.mem_write(vaddr, data)
    stack_lo, stack_hi = s['__stack_bottom'], s['__stack_top']
    uc.mem_write(stack_lo, struct.pack('<I', PAINT) * ((stack_hi - stack_lo) // 4))
    priv = s['stream_priv']
    uc.mem_write(priv, struct.pack('<I', PAINT) * (PRIV_BYTES // 4))
    uc.mem_write(IN, mp3)
    uc.mem_write(CTX, struct.pack(CTX_FMT, IN, len(mp3), OUT, out_cap, 0, 0, 0, 0, 0, 0, 0, 0))
    targets = list(seeks) + [0] * (8 - len(seeks))
    uc.mem_write(CTX + 0x100, struct.pack(STREAM_CTX_FMT,
                                          (1 if full else 0) | (2 if onstack else 0) | (8 if forward else 0),
                                          len(seeks), *targets, *([0] * 16), window))
    uc.reg_write(UC_ARM_REG_C1_C0_2, uc.reg_read(UC_ARM_REG_C1_C0_2) | (0xF << 20))
    uc.reg_write(UC_ARM_REG_FPEXC, 0x40000000)
    uc.reg_write(UC_ARM_REG_CPSR, 0x1DF)

    cnt = [0]
    marks = []                    # (seq, kind, result, skipped, instructions so far, stack, priv)
    stop, faults = [False], []
    sp_main = [0]

    def on_block(u, addr, size, d):
        cnt[0] += size >> 2

    def on_mark(u, addr, size, d):
        seq = u.reg_read(UC_ARM_REG_R0)
        if marks and marks[-1][0] == seq:
            return                                             # re-entered after a flush stop
        if not sp_main[0]:
            sp_main[0] = struct.unpack('<I', u.mem_read(CTX + 44, 4))[0]
        top = sp_main[0]
        depth = painted_depth(u, top - STACK_WINDOW, STACK_WINDOW, top)
        pdepth = painted_depth(u, priv, PRIV_BYTES, priv + PRIV_BYTES)
        marks.append((seq, u.reg_read(UC_ARM_REG_R1), signed(u.reg_read(UC_ARM_REG_R2)),
                      u.reg_read(UC_ARM_REG_R3), cnt[0], depth, pdepth))
        if len(marks) % FLUSH_EVERY == 0:
            stop[0] = True
            u.emu_stop()

    uc.hook_add(UC_HOOK_BLOCK, on_block)
    uc.hook_add(UC_HOOK_CODE, on_mark, begin=s['stream_mark'], end=s['stream_mark'])
    uc.hook_add(UC_HOOK_MEM_INVALID, lambda u, a, addr, size, v, d: faults.append((a, hex(addr), size)) and False)
    icount, unaligned = [0], []
    if check:
        if check is True:  # full --check (gates): per-instruction count vs block count
            def on_insn(u, addr, size, d):
                icount[0] += 1
            uc.hook_add(UC_HOOK_CODE, on_insn)
        # check='unaligned' (the replay) keeps only the access hook below: the
        # per-instruction hook above costs ~25x and counts what the block hook already does.

        def on_access(u, a, addr, size, v, d):
            if (size in (2, 4) and addr % size) or (size == 8 and addr % 4):
                if len(unaligned) < 20:
                    unaligned.append((hex(u.reg_read(UC_ARM_REG_PC)), hex(addr), size))
        uc.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, on_access)

    pc = s['_start']
    while True:
        try:
            uc.emu_start(pc, s['bench_done'], timeout=TIMEOUT_US)
        except UcError as e:
            return {'error': f'{e} at pc={uc.reg_read(UC_ARM_REG_PC):#x} faults={faults[:3]}'}
        pc = uc.reg_read(UC_ARM_REG_PC)
        if pc == s['bench_done']:
            break
        if not stop[0]:
            return {'error': f'stopped at pc={pc:#x} (timeout?) after {cnt[0]} instructions'}
        stop[0] = False
        uc.ctl_flush_tb()

    c = struct.unpack(CTX_FMT, uc.mem_read(CTX, 48))
    x = struct.unpack(STREAM_CTX_FMT, uc.mem_read(CTX + 0x100, 27 * 4))
    rc, samples, heap_peak = signed(c[4]), c[7], c[10]
    open_rc, end_rc, ch, rate, dur_lo, dur_hi, exact, memsize = (signed(x[10]), signed(x[11]), signed(x[12]),
                                                                  signed(x[13]), x[14], x[15], x[16], x[17])
    duration = signed(dur_hi) * (1 << 32) + dur_lo
    tells = x[18:26]
    pcm = bytes(uc.mem_read(OUT, samples * 2))
    calls, seeks_out, cur, off, skipped, prev_sk = [], [], None, 0, 0, 0
    full_len, full_hash = 0, hashlib.sha256()
    for i in range(1, len(marks)):
        seq, kind, res, sk, n_instr, depth, pdepth = marks[i]
        if kind == MARK_BEGIN:
            continue                                           # a baseline, not a call
        calls.append([kind, n_instr - marks[i - 1][4], depth, pdepth, res, sk])
        if cur is None and kind != MARK_SEEK:
            skipped = sk                                       # after open and the reads to the end, before any seek
        if kind == MARK_SEEK:
            # Frames dropped by this seek itself (the skipped counter is cumulative and this
            # run read to the end before seeking; the host's seek_skipped, seek-first, is the
            # same quantity). Seek 0 resets the counter (back to just-after-open: 0), so its
            # delta would go negative; report the cumulative value there, as the host does.
            tgt = seeks[len(seeks_out)]
            cur = {'target': tgt, 'rc': res, 'tell': tells[len(seeks_out)],
                   'skipped': sk if tgt == 0 else sk - prev_sk, 'reads': [], 'samples': 0,
                   'h': hashlib.sha256()}
            seeks_out.append(cur)
        elif kind == MARK_READ:
            if res > 0:
                chunk = pcm[off:off + 2 * res * ch]
                off += len(chunk)
                if cur is None:
                    full_len += len(chunk)
                    full_hash.update(chunk)
                else:
                    cur['h'].update(chunk)
                    cur['samples'] += res
            if cur is not None:
                cur['reads'].append(res)
        prev_sk = sk
    for ph in seeks_out:
        ph['sha256'] = ph.pop('h').hexdigest()
    return {'rc': rc, 'stream': True, 'full': full, 'onstack': onstack, 'open_rc': open_rc, 'end_rc': end_rc,
            'channels': ch, 'rate': rate, 'duration': duration, 'exact': exact, 'memsize': memsize,
            'skipped': skipped, 'samples': full_len // 2 // max(ch, 1), 'pcm_sha256': full_hash.hexdigest(),
            'calls': calls, 'seeks': seeks_out, 'heap': heap_peak, 'total': cnt[0], 'icount': icount[0],
            'unaligned': unaligned, 'faults': faults, 'file_len': len(mp3)}


def reference(path):
    codec = subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'a:0', '-show_entries',
                            'stream=codec_name,channels', '-of', 'csv=p=0', str(path)],
                           capture_output=True, text=True, check=True).stdout.strip().split(',')
    raw = subprocess.run(['ffmpeg', '-v', 'error', '-c:a', f'{codec[0]}float', '-i', str(path), '-f', 'f32le',
                          '-c:a', 'pcm_f32le', '-'], capture_output=True, check=True).stdout
    return codec[0], int(codec[1]), np.frombuffer(raw, dtype='<f4').reshape(-1, int(codec[1]))


def compare(pcm, ch, ref):
    """Align decoder output with the reference; RMS and max error in 16-bit LSB, ends trimmed."""
    if ch != ref.shape[1] or len(pcm) == 0:
        return {'error': f'channels {ch} vs reference {ref.shape[1]}'}
    x = pcm.reshape(-1, ch).astype(np.float64)
    y = np.clip(ref.astype(np.float64) * 32768.0, -32768, 32767)
    lmax, seg = 4608, min(16384, len(x) // 2)
    s0 = max(0, len(x) // 2 - seg // 2)
    xs = x[s0:s0 + seg, 0]
    best = None
    lo, hi = max(-lmax, -s0), min(lmax, len(y) - s0 - seg)
    if hi < lo:
        return {'error': 'outputs too short to align'}
    ys = y[s0 + lo:s0 + hi + seg, 0]
    corr = np.correlate(ys, xs, 'valid')
    for k in np.argsort(corr)[::-1][:8]:
        lag = lo + int(k)
        e = np.mean((y[s0 + lag:s0 + lag + seg, 0] - xs) ** 2)
        if best is None or e < best[1]:
            best = (lag, e)
    lag = best[0]
    i0, i1 = max(0, -lag) + 2304, min(len(x), len(y) - lag) - 2304
    if i1 <= i0:
        return {'error': 'no overlap'}
    d = x[i0:i1] - y[i0 + lag:i1 + lag]
    return {'lag': lag, 'rms_lsb': float(np.sqrt(np.mean(d ** 2))), 'max_lsb': float(np.max(np.abs(d))),
            'compared_samples': (i1 - i0), 'dec_len': len(x), 'ref_len': len(y)}


def main_stream(args, check):
    """--stream / --seek / --onstack runs: args = MANIFEST VARIANT OUT_JSON FILE..."""
    full, onstack = '--stream' in sys.argv, '--onstack' in sys.argv
    seeks = []
    if '--seek' in sys.argv:
        seeks = [int(t) for t in sys.argv[sys.argv.index('--seek') + 1].split(',')]
    if len(seeks) > 8:
        sys.exit('at most 8 seek targets')
    manifest = json.loads(pathlib.Path(args[0]).read_text())
    m = manifest[args[1]]
    if not m.get('stream'):
        sys.exit(f'{args[1]} is not a stream build')
    results = {'variant': args[1], 'decoder': m['decoder'], 'opt': m['opt'], 'sizes': m['sizes'],
               'thumb_code': m['thumb_code'], 'stream': True, 'files': {}}
    for f in map(pathlib.Path, args[3:]):
        data = f.read_bytes()
        if check:
            data = data[:4096]
        r = run_stream(m, data, full, seeks, onstack, check)
        results['files'][f.name] = r
        if 'error' in r:
            print(f'{args[1]} {f.name}: ERROR {r["error"]}', flush=True)
            continue
        if check:
            r['count_match'] = r['icount'] == r['total']
        worst = {k: max((c[1] for c in r['calls'] if c[0] == i), default=0) for i, k in MARK_NAMES.items()}
        stack = max((c[2] for c in r['calls']), default=0)
        priv = max((c[3] for c in r['calls']), default=0)
        line = (f'{args[1]} {f.name}: open {r["open_rc"]}, {len(r["calls"])} calls, {r["samples"]} samples, '
                f'skipped {r["skipped"]}, worst instr open/read/seek {worst["open"]}/{worst["read"]}/{worst["seek"]}, '
                f'stack {stack}, private {priv}, seeks {[(q["target"], q["rc"], q["samples"]) for q in r["seeks"]]}')
        if check:
            line += f', block count {r["total"]} vs per-insn {r["icount"]}, unaligned {r["unaligned"][:3]}'
        print(line, flush=True)
    pathlib.Path(args[2]).write_text(json.dumps(results, indent=1))
    return 0


def main():
    flags = ('--check', '--stream', '--onstack')
    args, skip = [], False
    for i, a in enumerate(sys.argv[1:], 1):
        if skip:
            skip = False
        elif a == '--seek':
            skip = True
        elif a not in flags:
            args.append(a)
    check = '--check' in sys.argv
    if len(args) < 4:
        sys.exit(__doc__)
    if any(f in sys.argv for f in ('--stream', '--seek', '--onstack')):
        return main_stream(args, check)
    manifest = json.loads(pathlib.Path(args[0]).read_text())
    m = manifest[args[1]]
    out_json = pathlib.Path(args[2])
    results = {'variant': args[1], 'decoder': m['decoder'], 'opt': m['opt'], 'sizes': m['sizes'],
               'thumb_code': m['thumb_code'], 'files': {}}
    l3_only = m['decoder'] in ('helix', 'pvmp3')
    for f in map(pathlib.Path, args[3:]):
        try:
            codec, ch_ref, ref = reference(f)
        except (subprocess.CalledProcessError, ValueError, IndexError):
            codec, ref = None, None          # damaged or free-format input: decode it, but no accuracy
        if l3_only and codec not in ('mp3', None):
            results['files'][f.name] = {'skipped': f'{codec}: Layer III only'}
            print(f'{args[1]} {f.name}: skipped ({codec})', flush=True)
            continue
        data = f.read_bytes()
        if check:
            data = data[:4096]
        r = run(m, data, check)
        if 'error' in r:
            results['files'][f.name] = r
            print(f'{args[1]} {f.name}: ERROR {r["error"]}', flush=True)
            continue
        pcm = r.pop('pcm')
        calls = r.pop('calls')
        dec_instr = sum(c[0] for c in calls)
        secs = r['samples'] / max(r['channels'], 1) / max(r['rate'], 1)
        peak = max((c[0] / (c[1] / r['channels'] / r['rate']) for c in calls if c[1] > 0), default=0.0)
        r.update({'codec': codec, 'decode_instr': dec_instr, 'audio_s': secs,
                  'mips_avg': dec_instr / secs / 1e6 if secs else None, 'mips_peak': peak / 1e6,
                  'n_calls': len(calls), 'max_call_instr': max((c[0] for c in calls), default=0),
                  'file_len': len(data)})
        r.pop('dump', None)
        if check:
            r['count_match'] = r['icount'] == r['total']
        elif ref is not None:
            r.update(compare(pcm, r['channels'], ref))
        else:
            r['no_reference'] = True
        results['files'][f.name] = r
        line = (f'{args[1]} {f.name}: {r["frames"]} frames, {r["empty"]} empty, {secs:.2f} s, '
                f'avg {r["mips_avg"] or 0:.2f} M instr/s, peak {r["mips_peak"]:.2f}, stack {r["stack"]}, '
                f'heap {r["heap"]}')
        if check:
            line += f', block count {r["total"]} vs per-insn {r["icount"]}, unaligned {r["unaligned"][:3]}'
        else:
            line += f', lag {r.get("lag")}, rms {r.get("rms_lsb", -1):.3f} LSB, max {r.get("max_lsb", -1):.0f}'
        print(line, flush=True)
    out_json.write_text(json.dumps(results, indent=1))
    return 0


if __name__ == '__main__':
    sys.exit(main())
