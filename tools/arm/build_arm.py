r"""Build the ARM1176 benchmark ELFs of MP3Nav-RS (SPEC 3, 8) for run_bench.py.

For each profile, builds the mp3nav-ffi staticlib with
  cargo +nightly build -p mp3nav-ffi --profile P --target armv6-none-eabi -Z build-std=core
  (RUSTFLAGS="-C target-cpu=arm1176jzf-s"; the target sets soft-float and +strict-align)
and links it with the harness copied from the spec author's mp3_bench (start.S, bench_main.c,
adapt_frame_api.c, bench.ld; Arm GNU 14.2, -mcpu=arm1176jzf-s -marm -mno-unaligned-access -O2,
the same harness build for every variant).

Variants: mp3nav_rs_O3 (profile release, opt-level 3), mp3nav_rs_s (profile release-size,
opt-level "s"). The panic handler calls the undefined symbol mp3nav_rs_panic_is_reachable, so a
link that succeeds proves that no panic path is left.

--thumb-harness: also builds <variant>_thumb, with bench_main.c and the adapter compiled with
-mthumb (start.S stays ARM), to check that Thumb callers reach the ARM decoder (gates.py).

Stream builds (plan 3): <variant>_stream (and <variant>_stream_thumb with --thumb-harness) link
start.S (run_on_stack), bench_main.c (-DBENCH_STREAM) and adapt_stream_api.c instead of
adapt_frame_api.c; run_bench.py --stream drives them.

The nightly is pinned (R34): the build stops unless rustc +nightly -Vv reports commit-date
2026-06-23, the toolchain of the published gates; --any-nightly builds with another nightly, and
gates.py then says that its numbers are not from the published toolchain.

Writes OUT/manifest.json in the format run_bench.py reads, plus the key 'toolchain': the lines of
rustc +nightly -Vv, the first line of arm-none-eabi-gcc --version, the pinned and the actual
commit-date, and whether --any-nightly was given. 'sizes' gives linked bytes by owner
(decoder = the staticlib: mp3nav-core, mp3nav-ffi, core, compiler_builtins; harness; libgcc;
libc) and kind (text, rodata, data, bss), from the link map.

usage: python -P tools/arm/build_arm.py OUT [--thumb-harness] [--any-nightly]
"""
import json, os, pathlib, re, shutil, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
INCLUDE = ROOT / 'crates' / 'mp3nav-ffi' / 'include'
TOOLS = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin'
TARGET = 'armv6-none-eabi'
NIGHTLY = '2026-06-23'      # commit-date of the nightly that the README's gates were measured with
LIB = 'libmp3nav_ffi.a'
VARIANTS = {'mp3nav_rs_O3': ('release', 'O3'), 'mp3nav_rs_s': ('release-size', 'Os')}
CPU = ['-mcpu=arm1176jzf-s', '-mno-unaligned-access', '-mfloat-abi=soft']
CFLAGS = ['-O2', '-ffunction-sections', '-fdata-sections', '-DNDEBUG', '-g0']
STREAM_SYMS = ('stream_mark', 'stream_priv', 'run_on_stack')
SYMS = ('_start', 'bench_done', 'bench_mark', 'bench_main', '__stack_bottom', '__stack_top', '__heap_start')
KINDS = (('.text', 'text'), ('.glue', 'text'), ('.vfp11', 'text'), ('.v4_bx', 'text'), ('.ARM.ex', 'text'),
         ('.rodata', 'rodata'), ('.data', 'data'), ('.bss', 'bss'), ('COMMON', 'bss'))


def tool(name):
    p = shutil.which(f'arm-none-eabi-{name}', path=TOOLS + os.pathsep + os.environ.get('PATH', ''))
    if not p:
        sys.exit(f'arm-none-eabi-{name} not found')
    return p


def run(cmd, env=None):
    r = subprocess.run([str(c) for c in cmd], cwd=ROOT, env=env, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'FAILED: {" ".join(map(str, cmd))}\n{r.stdout}{r.stderr}')
    return r.stdout


def nightly_date(vv):
    """The commit-date of rustc -Vv output, or None."""
    m = re.search(r'^commit-date: (\S+)$', vv, re.M)
    return m and m.group(1)


def toolchain(any_nightly):
    """The toolchain record of the manifest; exits on a nightly other than NIGHTLY (R34)."""
    vv = run(['rustc', '+nightly', '-Vv'])
    date = nightly_date(vv)
    if date != NIGHTLY and not any_nightly:
        sys.exit(f'rustc +nightly has commit-date {date}, not the pinned {NIGHTLY} of the published '
                 f'gates; pass --any-nightly to build with it anyway')
    return {'rustc': vv.strip().splitlines(), 'gcc': run([tool('gcc'), '--version']).splitlines()[0],
            'pinned_nightly': NIGHTLY, 'nightly': date, 'any_nightly': any_nightly}


def cargo(profile):
    env = dict(os.environ, RUSTFLAGS='-C target-cpu=arm1176jzf-s')
    run(['cargo', '+nightly', 'build', '--locked', '-p', 'mp3nav-ffi', '--profile', profile, '--target', TARGET,
         '-Z', 'build-std=core'], env=env)
    return ROOT / 'target' / TARGET / profile / LIB


def map_sizes(text):
    """Linked bytes by owner and kind, from the input-section lines of a GNU ld map."""
    sizes, pending = {}, None
    for line in text.split('Linker script and memory map', 1)[1].splitlines():
        if pending:                 # a long section name stands alone; address, size, owner follow
            m = re.match(r'^\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+(\S.*)$', line)
            sec, pending = pending, None
        else:
            m = re.match(r'^ (\S+)(?:\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+(\S.*))?$', line)
            if m and m.group(2) is None:
                pending = m.group(1)
                continue
            sec = m and m.group(1)
            m = m and re.match(r'^ \S+\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+(\S.*)$', line)
        if not m:
            continue
        size, owner = int(m.group(1), 16), m.group(2)
        kind = next((k for p, k in KINDS if sec.startswith(p)), None)
        if kind is None or size == 0:
            continue
        who = ('decoder' if LIB in owner else 'libgcc' if 'libgcc' in owner
               else 'libc' if re.search(r'lib(c|c_nano|nosys|m)\.a', owner) else 'harness')
        sizes.setdefault(who, {}).setdefault(kind, 0)
        sizes[who][kind] += size
    return sizes


def symbols(elf):
    syms = {}
    for line in run([tool('nm'), '--special-syms', elf]).splitlines():
        parts = line.split()
        if len(parts) == 3:
            syms.setdefault(parts[2], int(parts[0], 16))
    return syms


def link(name, lib, opt, thumb, out, stream=False):
    bdir = out / name
    if bdir.exists():
        shutil.rmtree(bdir)
    bdir.mkdir(parents=True)
    shutil.copyfile(lib, bdir / LIB)
    objs = []
    for src in ('start.S', 'bench_main.c', 'adapt_stream_api.c' if stream else 'adapt_frame_api.c'):
        mode = '-mthumb' if thumb and src.endswith('.c') else '-marm'
        obj = bdir / (pathlib.Path(src).stem + '.o')
        run([tool('gcc'), *CPU, mode, *CFLAGS, *(['-DBENCH_STREAM'] if stream else []), f'-I{HERE}',
             f'-I{INCLUDE}', '-c', HERE / src, '-o', obj])
        objs.append(obj)
    elf, mapf = bdir / 'bench.elf', bdir / 'bench.map'
    run([tool('gcc'), *CPU, '-marm', '-nostartfiles', '--specs=nano.specs', '-T', HERE / 'bench.ld',
         '-Wl,--gc-sections', '-Wl,--no-warn-rwx-segments', f'-Wl,-Map={mapf}', '-o', elf, *objs,
         bdir / LIB, '-lc', '-lgcc'])
    syms = symbols(elf)
    sizes = map_sizes(mapf.read_text(errors='replace'))
    thumb_code = any(n == '$t' or n.startswith('$t.') for n in syms)
    d = sizes.get('decoder', {})
    print(f'{name:20s}: decoder text {d.get("text", 0):6d}  rodata {d.get("rodata", 0):6d}  '
          f'data {d.get("data", 0):4d}  bss {d.get("bss", 0):4d}  | harness '
          f'{sum(sizes.get("harness", {}).values()):5d}  libgcc {sum(sizes.get("libgcc", {}).values()):5d}  '
          f'libc {sum(sizes.get("libc", {}).values()):5d}' + ('  THUMB CODE LINKED' if thumb_code else ''))
    return {'decoder': 'mp3nav_rs', 'opt': opt, 'elf': str(elf), 'vfp': False,
            'syms': {k: syms[k] for k in (tuple(x for x in SYMS if x != 'bench_mark') + STREAM_SYMS if stream else SYMS)}, 'thumb_code': thumb_code,
            'thumb_harness': thumb, 'stream': stream,
            'sizes': sizes}


def main():
    args = [a for a in sys.argv[1:] if a not in ('--thumb-harness', '--any-nightly')]
    if len(args) != 1:
        sys.exit(__doc__)
    manifest = {'toolchain': toolchain('--any-nightly' in sys.argv)}
    out = pathlib.Path(args[0]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for name, (profile, opt) in VARIANTS.items():
        lib = cargo(profile)
        manifest[name] = link(name, lib, opt, False, out)
        manifest[name + '_stream'] = link(name + '_stream', lib, opt, False, out, True)
        if '--thumb-harness' in sys.argv:
            manifest[name + '_thumb'] = link(name + '_thumb', lib, opt, True, out)
            manifest[name + '_stream_thumb'] = link(name + '_stream_thumb', lib, opt, True, out, True)
    (out / 'manifest.json').write_text(json.dumps(manifest, indent=1), newline='\n')
    return 0


if __name__ == '__main__':
    sys.exit(main())
