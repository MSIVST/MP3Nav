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

usage: python -P run_bench.py MANIFEST VARIANT OUT_JSON FILE... [--check]
"""
import json, pathlib, struct, subprocess, sys

import numpy as np
from unicorn import (UC_ARCH_ARM, UC_HOOK_BLOCK, UC_HOOK_CODE, UC_HOOK_MEM_INVALID, UC_HOOK_MEM_READ,
                     UC_HOOK_MEM_WRITE, UC_MODE_ARM, UC_PROT_ALL, UC_PROT_EXEC, UC_PROT_READ, Uc, UcError)
from unicorn.arm_const import (UC_ARM_REG_C1_C0_2, UC_ARM_REG_CPSR, UC_ARM_REG_FPEXC, UC_ARM_REG_PC,
                               UC_ARM_REG_R0, UC_CPU_ARM_1176)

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
        def on_insn(u, addr, size, d):
            icount[0] += 1
        uc.hook_add(UC_HOOK_CODE, on_insn)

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


def main():
    args = [a for a in sys.argv[1:] if a != '--check']
    check = '--check' in sys.argv
    if len(args) < 4:
        sys.exit(__doc__)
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
