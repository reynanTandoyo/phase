"""environment.py <phase.exe> <new folder>: a new terminal, another PATH with the same programs, a phase
update and a new build number select no test that they cannot change (GitHub #88 and #89)."""
import json, os, pathlib, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = str(pathlib.Path(sys.argv[1]).resolve()), pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit(f'{LAB} exists already')
LAB.mkdir(parents=True)
BASE = {k: v for k, v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k not in ('VIRTUAL_ENV', 'AGY_X')}

def sh(cmd, cwd, env, check=False):
    r = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd, str))
    if check and r.returncode: raise SystemExit(f'{cmd}: {r.stdout[-1500:]}{r.stderr[-1500:]}')
    return r

class P:
    def __init__(s, n, env, files, *setup):
        s.n, s.env, s.root, s.out = n, env, LAB / n, []
        for f, t in {'phase.toml': 'live_check_cmd = "exit 0"\n', **files}.items():
            p = s.root / f; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(t, encoding='utf-8', newline='\n')
        for c in setup: sh(c, s.root, env, True)
        for a in (['init', '-q', '-b', 'main'], ['config', 'user.email', 't@example.com'], ['config', 'user.name', 'T'],
                  ['config', 'core.autocrlf', 'false'], ['add', '-A'], ['commit', '-qm', 's']): sh(['git', *a], s.root, env, True)
    def run(s, *a, env=None):
        r = sh([EXE, '--json', 'test-changed', *a], s.root, env or s.env)
        try: d = json.loads(r.stdout)
        except Exception: d = {'raw': r.stdout[-1500:] + r.stderr[-2500:]}
        data = d.get('data') if isinstance(d.get('data'), dict) else {}
        s.raw, s.code = d, r.returncode
        s.sel = {u['id']: u.get('reason') for u in data.get('selected') or []}
        return s
    def ok(s, name, cond):
        s.out.append(f"{'ok  ' if cond else 'FAIL'} {s.n} - {name}" + ('' if cond else f' :: {str((s.code, s.sel, s.raw))[:2500]}'))
    def picks(s, name, expected, env=None):
        s.run(env=env); s.ok(name, s.code == 0 and set(s.sel) == set(expected))
    def same_programs(s, folder):
        """The changes of the environment that can change no test."""
        (folder / 'bin' / f'new-{s.n}.txt').write_text('new\n', encoding='utf-8')
        s.picks('a new file in a PATH folder picks nothing', [])
        s.picks('a new variable of a terminal picks nothing', [], {**s.env, 'AGY_X': '1'})
        s.picks('an empty folder in front of PATH picks nothing', [], front(s.env, folder / 'empty'))
        s.picks('the same folder twice in PATH picks nothing', [], front(s.env, folder / 'bin'))

def front(env, folder):
    return {**env, 'PATH': str(folder) + os.pathsep + env['PATH']}

def dart(folder, env):
    t = lambda c: f"import 'package:flutter_test/flutter_test.dart';\nimport 'package:fl/{c}.dart';\nvoid main() {{ test('{c}', () {{ expect({c}, 1); }}); }}\n"
    pubspec = 'name: fl\nversion: 1.0.0+1\nenvironment:\n  sdk: ">=3.0.0 <4.0.0"\ndependencies:\n  flutter:\n    sdk: flutter\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n'
    p = P('dart', env, {'.gitignore': '.dart_tool/\nbuild/\n.flutter-plugins*\n', 'pubspec.yaml': pubspec,
        'lib/a.dart': 'const a = 1;\n', 'lib/b.dart': 'const b = 1;\n', 'test/a_test.dart': t('a'), 'test/b_test.dart': t('b'),
        'test/pubspec_test.dart': "import 'dart:io';\nimport 'package:flutter_test/flutter_test.dart';\nvoid main() { test('p', () { expect(File('pubspec.yaml').readAsStringSync(), contains('name: fl')); }); }\n"},
        'flutter pub get --offline')
    p.run('--all'); p.ok('the full run passes', p.code == 0)
    p.picks('the second run picks nothing', [])
    p.same_programs(folder)
    spec = p.root / 'pubspec.yaml'
    spec.write_text(spec.read_text(encoding='utf-8').replace('1.0.0+1', '1.0.0+2'), encoding='utf-8', newline='\n')
    p.picks('a new build number picks only the test that reads pubspec.yaml', ['dart:test/pubspec_test.dart'])
    return p.out

def python(folder, env):
    p = P('python', env, {'.gitignore': '__pycache__/\n.pytest_cache/\n', 'pytest.ini': '[pytest]\n',
        'phase.toml': "live_check_cmd = \"exit 0\"\n[test_select]\npython_runner = 'python -m pytest'\n",
        'test_a.py': 'def test_a():\n    pass\n', 'test_b.py': 'def test_b():\n    pass\n',
        'test_tool.py': 'import subprocess\ndef test_tool():\n    assert subprocess.run("labtool", shell=True, capture_output=True).returncode == 0\n'})
    p.run('--all'); p.ok('the full run passes', p.code == 0)
    p.picks('the second run picks nothing', [])
    p.same_programs(folder)
    (folder / 'other' / 'labtool.cmd').write_text('@echo other\r\n', encoding='utf-8')
    p.picks('another labtool in front of PATH picks its user', ['python:test_tool.py'], front(p.env, folder / 'other'))
    return p.out

t0 = time.time(); bad = 0
# phase leaves out folders below the temp folder, so the PATH folders are in the home folder.
folder = pathlib.Path(tempfile.mkdtemp(prefix='phase-live-path-', dir=pathlib.Path.home()))
try:
    for d in ('bin', 'empty', 'other'): (folder / d).mkdir()
    (folder / 'bin' / 'labtool.cmd').write_text('@echo real\r\n', encoding='utf-8')
    env = {**BASE, 'PATH': os.pathsep.join([os.environ['LIVE_TOOLS'], str(folder / 'bin'), BASE['PATH']])}
    with ThreadPoolExecutor(2) as ex:
        for job, f in [(j, ex.submit(j, folder, env)) for j in (dart, python)]:
            try: lines = f.result()
            except BaseException as e: lines = [f'FAIL {job.__name__} - {type(e).__name__}: {e}'[:3000]]
            for line in lines: bad += line.startswith('FAIL'); print(line, flush=True)
finally:
    shutil.rmtree(folder, ignore_errors=True)
print('FAILED' if bad else 'ALL OK', bad, f'{time.time() - t0:.0f}s'); sys.exit(bad > 0)
