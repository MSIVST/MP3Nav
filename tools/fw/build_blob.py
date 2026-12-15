"""Build the MP3Nav-RS firmware blob: Garmin harness.c + libmp3nav_ffi.a (release-size).
Paths: this repo is two levels up; the harness sources live in the Garmin project
(MP3NAV_GARMIN, default C:\\.Claude_Garmin). Outputs harness.o/.elf/.bin next to this script;
run build_arm.py first so target/armv6-none-eabi/release-size/libmp3nav_ffi.a exists.
"""
import os, pathlib, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
RS = HERE.parent.parent
GARMIN = pathlib.Path(os.environ.get('MP3NAV_GARMIN', r'C:\.Claude_Garmin'))
GCC = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin\arm-none-eabi-gcc.exe'
OBJCOPY = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin\arm-none-eabi-objcopy.exe'
NM = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin\arm-none-eabi-nm.exe'

inc = HERE / 'include'
inc.mkdir(parents=True, exist_ok=True)
for src_name, dst_names in [
    ('mp3nav_rs.h', ['mp3nav.h', 'mp3nav_rs.h']),
    ('mp3nav_rs_onstack.h', ['mp3nav_onstack.h', 'mp3nav_rs_onstack.h']),
]:
    data = (RS / 'crates/mp3nav-ffi/include' / src_name).read_bytes()
    for d in dst_names:
        (inc / d).write_bytes(data)

cf = ['-mcpu=arm1176jzf-s', '-mfloat-abi=soft', '-mthumb', '-mno-unaligned-access', '-Os',
      '-ffunction-sections', '-fdata-sections']
o = HERE / 'harness.o'
subprocess.run([GCC, *cf, '-I', str(inc), '-c', str(GARMIN / 'scripts/mp3nav_fw/harness.c'), '-o', str(o)], check=True)
lib = RS / 'target/armv6-none-eabi/release-size/libmp3nav_ffi.a'
elf = HERE / 'harness.elf'
r = subprocess.run([GCC, *cf, '-nostartfiles', '--specs=nano.specs', '-T', str(GARMIN / 'scripts/mp3nav_fw/harness.ld'),
                    '-Wl,--gc-sections', '-Wl,--no-warn-rwx-segments', '-o', str(elf), str(o),
                    str(lib), '-lc', '-lgcc'], capture_output=True, text=True)
print(r.stdout[-2000:], r.stderr[-3000:])
if r.returncode != 0:
    sys.exit(r.returncode)
subprocess.run([OBJCOPY, '-O', 'binary', str(elf), str(HERE / 'harness.bin')], check=True)
syms = subprocess.run([NM, str(elf)], capture_output=True, text=True).stdout
bss = {l.split()[2]: int(l.split()[0], 16) for l in syms.splitlines() if len(l.split()) == 3 and l.split()[2] in ('__bss_start', '__bss_end')}
size = subprocess.run([NM, '-S', str(elf)], capture_output=True, text=True).stdout
tot_text = tot_ro = 0
for line in size.splitlines():
    p = line.split()
    if len(p) == 4:
        try:
            sz = int(p[1], 16)
        except ValueError:
            continue
        if p[2] in 'Tt':
            tot_text += sz
        elif p[2] in 'Rr':
            tot_ro += sz
print(f'harness.bin bytes={(HERE / "harness.bin").stat().st_size} text~{tot_text} rodata~{tot_ro} bss {bss}')
for line in size.splitlines():
    if 'harness_main' in line or 'mp3nav_open' in line:
        print(line)
