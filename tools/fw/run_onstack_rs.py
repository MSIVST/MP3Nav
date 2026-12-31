"""MP3Nav-RS blob runner: adapted from Garmin scripts/mp3nav_fw/run_onstack.py.
Records Rust PCM baselines on first run (direct mode), then verifies like the original:
direct == recorded, onstack == direct, seek consistency, stack guards, alignment (env).
"""
import hashlib, json, os, pathlib, struct, subprocess, sys
_garmin_env = os.environ.get('MP3NAV_GARMIN')
if not _garmin_env:
    sys.exit('Set MP3NAV_GARMIN to the device firmware project directory')
GARMIN_SCRIPTS = pathlib.Path(_garmin_env) / 'scripts/mp3nav_fw'
sys.path.insert(0, str(GARMIN_SCRIPTS))
import importlib.util
spec = importlib.util.spec_from_file_location('ros', str(GARMIN_SCRIPTS / 'run_onstack.py'))
ros = importlib.util.module_from_spec(spec)
sys.modules['ros'] = ros
# Prevent main() execution: the module only runs main under __main__, safe to load.
spec.loader.exec_module(ros)

HERE = pathlib.Path(__file__).resolve().parent
FIXTURES = pathlib.Path(os.environ.get('MP3NAV_FIXTURES', str(HERE.parents[2] / 'libmad-arm1176-starter' / 'tests' / 'fixtures')))
NM = r'C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin\arm-none-eabi-nm.exe'
BASELINES = HERE / 'mp3nav_pcm_rs.json'

def load_img():
    syms = subprocess.run([NM, str(HERE / 'harness.elf')], capture_output=True, text=True).stdout
    bss = {l.split()[2]: int(l.split()[0], 16) for l in syms.splitlines() if len(l.split()) == 3 and l.split()[2] in ('__bss_start', '__bss_end')}
    return (HERE / 'harness.bin').read_bytes(), bss['__bss_start'], bss['__bss_end']

def main():
    fw = open(sys.argv[1], 'rb').read()
    if len(fw) != ros.FW_SIZE:
        sys.exit(f'{sys.argv[1]}: {len(fw)} bytes, expected {ros.FW_SIZE}')
    names = json.loads((FIXTURES / 'mp3nav_pcm.json').read_text())['arm1176-fpm-arm']
    only = sys.argv[2] if len(sys.argv) > 2 else ''
    img = load_img()
    record = {}
    if BASELINES.exists():
        record = json.loads(BASELINES.read_text())
    ok, peak_direct, peak_priv, peak_task = True, 0, 0, 0
    dirty = False
    for name in sorted(names):
        if only not in name:
            continue
        mp3 = (FIXTURES / f'{name}.mp3').read_bytes()
        d = ros.run(fw, img, mp3, 'direct', 65536)
        if 'error' in d:
            print(f'FAIL {name}: EMULATION ERROR direct {d.get("error")}'); ok = False; continue
        sha = hashlib.sha256(d['pcm']).hexdigest()
        e = record.get(name)
        if e is None:
            e = {'sha256': sha, 'samples': d['samples'] // max(d['channels'], 1), 'channels': d['channels']}
            record[name] = e
            dirty = True
            print(f'recorded {name}: sha {sha[:12]} samples {e["samples"]} ch {e["channels"]}')
        o = ros.run(fw, img, mp3, 'onstack', 2048)
        if 'error' in o:
            print(f'FAIL {name}: EMULATION ERROR onstack {o.get("error")}'); ok = False; continue
        good = (d['rc'] == 0 and sha == e['sha256'] and d['samples'] == e['samples'] * e['channels']
                and o['pcm'] == d['pcm'] and o['rc'] == 0 and ros.stack_ok(o, 2048) and not d['unaligned'])
        line = (f'{name}: direct {"==" if sha == e["sha256"] else "!="} recorded, run-on-stack '
                f'{"==" if o["pcm"] == d["pcm"] else "!="} direct; stack direct {d["main_used"]} B, '
                f'private {o["priv_used"]} B, task {o["main_used"]} B; checks {o["checks"]}, '
                f'violations {len(o["violations"])}, limit restored {o["limit_restored"]}, '
                f'guards {o["main_guard"] and o["priv_guard"]}'
                + (f'; unaligned accesses {len(d["unaligned"])} {d["unaligned"][:3]}' if ros.CHECK_ALIGNMENT else ''))
        secs = d['samples'] / max(d['channels'], 1) / max(d['rate'], 1)
        line += f'; {d["insns"] / secs / 1e6:.1f} M instructions per audio second'
        peak_direct, peak_priv, peak_task = (max(peak_direct, d['main_used']), max(peak_priv, o['priv_used']),
                                             max(peak_task, o['main_used']))
        if d['duration'] > 0:
            t = d['duration'] // 2
            sd = ros.run(fw, img, mp3, 'direct', 65536, t)
            so = ros.run(fw, img, mp3, 'onstack', 2048, t)
            if 'error' in sd or 'error' in so:
                good = False; line += f'; seek EMULATION ERROR {sd.get("error") or so.get("error")}'
            else:
                n_after = sd['samples'] // max(sd['channels'], 1)
                same = sd['pcm'] == so['pcm'] and sd['rc'] == so['rc'] == 0
                good &= same and ros.stack_ok(so, 2048)
                peak_priv = max(peak_priv, so['priv_used'])
                line += f'; seek {t}: {n_after} left (ideal {d["duration"] - t}), run-on-stack == direct {same}'
        print(('ok   ' if good else 'FAIL ') + line)
        ok &= good
    if dirty:
        BASELINES.write_text(json.dumps(record, indent=1, sort_keys=True))
        print(f'wrote {BASELINES}')
    print(f'peak stack: direct {peak_direct} B; through run-on-stack: private {peak_priv} B of {ros.PRIV_WORDS * 4}, '
          f'task {peak_task} B of 2048')
    print('ONSTACK TEST OK' if ok else 'ONSTACK TEST FAILED')
    return 0 if ok else 1

if __name__ == '__main__':
    sys.exit(main())
