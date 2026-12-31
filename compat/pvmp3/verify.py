"""Build and verify compat/pvmp3 on host and ARM1176 (ARM + Thumb, direct + on-stack).

usage: python -P compat/pvmp3/verify.py
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
INCLUDE = ROOT / 'crates' / 'mp3nav-ffi' / 'include'
ARM_DIR = ROOT / 'tools' / 'arm'
ARM_TOOLS = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin'
FIXTURES = pathlib.Path(os.environ.get(
    'MP3NAV_FIXTURES',
    str(ROOT.parent / 'libmad-arm1176-starter' / 'tests' / 'fixtures'),
))


def run(cmd, cwd=ROOT, env=None):
    r = subprocess.run([str(c) for c in cmd], cwd=cwd, env=env, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f'FAILED ({r.returncode}): {" ".join(map(str, cmd))}\n{r.stdout}{r.stderr}')
    return r.stdout


def find_arm_tool(name):
    p = shutil.which(f'arm-none-eabi-{name}', path=ARM_TOOLS + os.pathsep + os.environ.get('PATH', ''))
    if not p:
        sys.exit(f'arm-none-eabi-{name} not found')
    return p


def verify_host(tmp):
    # Ensure host staticlib is built.
    run(['cargo', 'build', '--locked', '--release', '-p', 'mp3nav-ffi'])
    lib_candidates = [
        ROOT / 'target' / 'release' / 'mp3nav_ffi.lib',
        ROOT / 'target' / 'release' / 'libmp3nav_ffi.a',
    ]
    lib = next((p for p in lib_candidates if p.is_file()), None)
    if not lib:
        sys.exit(f'host staticlib not found in {ROOT / "target" / "release"}')

    cc = shutil.which('gcc') or shutil.which('clang')
    if not cc:
        sys.exit('host C compiler (gcc or clang) not found')

    l3_m1 = FIXTURES / 'valid' / 'm1_cbr128_stereo_tone.mp3'
    l3_m2 = FIXTURES / 'valid' / 'm2_cbr64_22k_mono_sweep.mp3'
    l2_m1 = FIXTURES / 'valid' / 'l2_m1_192_stereo_sweep.mp3'
    l1_candidates = sorted((ROOT / 'target' / 'l12').rglob('l1_*.mp1'))
    extra_args = [str(l1_candidates[0])] if l1_candidates else []

    for mode, extra_defs in (
        ('direct', []),
        ('onstack', ['-DMP3NAV_PVMP3_RUN_ON_STACK_EXTERN=test_run_on_stack', '-DTEST_WITH_RUN_ON_STACK']),
    ):
        exe = tmp / f'test_pvmp3_{mode}{".exe" if os.name == "nt" else ""}'
        cmd = [
            cc, '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-Wpedantic',
            f'-I{INCLUDE}', f'-I{HERE}',
            *extra_defs,
            HERE / 'pvmp3_compat.c',
            HERE / 'test_pvmp3_compat.c',
            lib,
            '-o', exe,
        ]
        run(cmd)
        out = run([exe, l3_m1, l3_m2, l2_m1, *extra_args])
        print(f'=== host ({mode}) ===')
        print(out.strip())


def verify_arm(tmp):
    arm_lib = ROOT / 'target' / 'armv6-none-eabi' / 'release' / 'libmp3nav_ffi.a'
    if not arm_lib.is_file():
        env = dict(os.environ, RUSTFLAGS='-C target-cpu=arm1176jzf-s')
        run(['cargo', '+nightly', 'build', '--locked', '-p', 'mp3nav-ffi', '--release',
             '--target', 'armv6-none-eabi', '-Z', 'build-std=core'], env=env)

    gcc = find_arm_tool('gcc')
    size_tool = find_arm_tool('size')
    cpu = ['-mcpu=arm1176jzf-s', '-mno-unaligned-access', '-mfloat-abi=soft']
    cflags = ['-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-Wpedantic',
              '-ffunction-sections', '-fdata-sections', '-DNDEBUG']

    # Tiny bare-metal entry that references all 4 pvmp3 symbols to verify panic-free link.
    stub_c = tmp / 'arm_link_stub.c'
    stub_c.write_text(
        '#include "pvmp3_compat.h"\n'
        'static unsigned char g_mem[32768];\n'
        'static short g_pcm[2304];\n'
        'static unsigned char g_in[64];\n'
        'void bench_main(void) {\n'
        '    tPVMP3DecoderExternal ext = {0};\n'
        '    volatile uint32_t req = pvmp3_decoderMemRequirements();\n'
        '    if (req <= sizeof(g_mem)) {\n'
        '        pvmp3_InitDecoder(&ext, g_mem);\n'
        '        ext.pInputBuffer = g_in;\n'
        '        ext.inputBufferCurrentLength = (int32_t)sizeof(g_in);\n'
        '        ext.pOutputBuffer = g_pcm;\n'
        '        ext.outputFrameSize = 2304;\n'
        '        (void)pvmp3_framedecoder(&ext, g_mem);\n'
        '        pvmp3_resetDecoder(g_mem);\n'
        '    }\n'
        '}\n',
        encoding='utf-8',
    )

    start_o = tmp / 'start.o'
    run([gcc, *cpu, '-marm', '-c', ARM_DIR / 'start.S', '-o', start_o])

    print('=== ARM1176 cross-compile & panic-free link ===')
    for mode_name, isa, defs in (
        ('arm-direct',    '-marm',   []),
        ('thumb-direct',  '-mthumb', []),
        ('arm-onstack',   '-marm',   ['-DMP3NAV_PVMP3_RUN_ON_STACK_EXTERN=run_on_stack']),
        ('thumb-onstack', '-mthumb', ['-DMP3NAV_PVMP3_RUN_ON_STACK_EXTERN=run_on_stack']),
        ('arm-minimal',   '-marm',   ['-DMP3NAV_PVMP3_DROP_TRUNCATED=1', '-DMP3NAV_PVMP3_SILENCE_ON_BAD=0']),
    ):
        compat_o = tmp / f'pvmp3_compat_{mode_name}.o'
        stub_o = tmp / f'stub_{mode_name}.o'
        elf = tmp / f'pvmp3_{mode_name}.elf'
        run([gcc, *cpu, isa, *cflags, *defs, f'-I{INCLUDE}', f'-I{HERE}',
             '-c', HERE / 'pvmp3_compat.c', '-o', compat_o])
        run([gcc, *cpu, isa, *cflags, f'-I{HERE}', '-c', stub_c, '-o', stub_o])
        run([gcc, *cpu, '-marm', '-nostartfiles', '--specs=nano.specs',
             '-T', ARM_DIR / 'bench.ld', '-Wl,--gc-sections', '-Wl,--no-warn-rwx-segments',
             '-o', elf, start_o, stub_o, compat_o, arm_lib, '-lc', '-lgcc'])
        sz_lines = run([size_tool, compat_o]).strip().splitlines()
        compat_sz = sz_lines[-1].strip() if sz_lines else ''
        print(f'PASS {mode_name:14s}: panic-free link OK | compat .o size: {compat_sz}')


def main():
    with tempfile.TemporaryDirectory(prefix='mp3nav-pvmp3-') as td:
        tmp = pathlib.Path(td)
        verify_host(tmp)
        verify_arm(tmp)
    print('ALL PVMP3 COMPAT CHECKS PASS')
    return 0


if __name__ == '__main__':
    sys.exit(main())
