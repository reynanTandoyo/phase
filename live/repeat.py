"""repeat.py <phase.exe> <new folder>: a failed step is repeated in the same `phase run test`, and only that step (GitHub #87)."""
import json, os, pathlib, subprocess, sys, time
EXE, LAB = str(pathlib.Path(sys.argv[1]).resolve()), pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit(f'{LAB} exists already')
ROOT, RAN = LAB / 'repo', LAB / 'ran'
ROOT.mkdir(parents=True); RAN.mkdir()
env = {k: v for k, v in os.environ.items() if k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')}
env['PATH'] = os.pathsep.join([os.environ['LIVE_TOOLS'], env['PATH']])
# Each test notes that it ran. `flaky` fails in all three tries of
# `phase test-changed`. `always` fails once, under the tracer, so phase runs it every time from then on.
NOTE = f'import os, pathlib\nRAN = pathlib.Path({str(RAN)!r})\ndef note(name):\n    p = RAN / name\n    n = int(p.read_text()) if p.exists() else 0\n    p.write_text(str(n + 1))\n    return n\n'
FILES = {
    '.gitignore': '__pycache__/\n.pytest_cache/\n', 'pytest.ini': '[pytest]\npythonpath = .\n', 'note.py': NOTE,
    'test_flaky.py': 'from note import note\ndef test_flaky():\n    assert note("flaky") >= 3\n',
    'test_always.py': 'from note import note\ndef test_always():\n    assert note("always") >= 1\n',
    'test_plain.py': 'from note import note\ndef test_plain():\n    note("plain")\n',
    'phase.toml': f"presets = ['python']\nretry_failed_alone = true\ntest_cmd = '\"{EXE}\" test-changed'\nbuild_cmd = 'exit 0'\nlive_check_cmd = 'exit 0'\n[test_select]\npython_runner = 'python -m pytest'\n",
}
for name, text in FILES.items(): (ROOT / name).write_text(text, encoding='utf-8', newline='\n')
def run(*args, check=True):
    r = subprocess.run(args, cwd=ROOT, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace')
    if check and r.returncode: sys.exit(f'{args}: exit {r.returncode}\n{r.stdout[-2500:]}{r.stderr[-2500:]}')
    return r
for args in (['git', 'init', '-q', '-b', 'main'], ['git', 'config', 'user.email', 't@example.com'], ['git', 'config', 'user.name', 'T'],
             [EXE, 'hooks', 'install'], ['git', 'add', '-A'], ['git', 'commit', '-qm', 'start'], [EXE, 'start']): run(*args)
# Every test imports note.py, so this change selects all of them.
(ROOT / 'note.py').write_text(NOTE + '# changed\n', encoding='utf-8', newline='\n')
for args in (['git', 'commit', '-qam', 'change'], [EXE, 'advance']): run(*args)
start = time.time()
r = run(EXE, '--json', 'run', 'test', check=False)
ran = {p.name: int(p.read_text()) for p in RAN.iterdir()}
data = json.loads(r.stdout or '{}').get('data') or {}
bad = 0
def ok(name, cond, info=''):
    global bad
    bad += not cond
    print(('ok   ' if cond else 'FAIL ') + name + ('' if cond else f' :: {info}'), flush=True)
ok('the run passes after the repeat', r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:])
ok('the step is listed as passed only when repeated', data.get('passed_only_alone') == ['python:test_flaky.py'], data.get('passed_only_alone'))
ok('the failed test ran again', ran.get('flaky') == 4, ran)
ok('the test that always runs did not run again', ran.get('always') == 2, ran)
ok('the test that passed did not run again', ran.get('plain') == 1, ran)
ok('no second wait in the queue', 'without other projects beside them' not in r.stderr, r.stderr[-3000:])
print(f'{ran} {time.time() - start:.0f}s'); print(r.stderr[-1800:]) if bad or '-v' in sys.argv else None
sys.exit(bad > 0)
