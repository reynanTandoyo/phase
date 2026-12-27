"""projects.py <phase.exe> <new folder> [names]: real projects for GitHub #52 #59 #60 #61 #63 #65 #66."""
import json, os, pathlib, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
FAKE = os.environ['LIVE_TOOLS']
if LAB.exists(): sys.exit(f'{LAB} exists already')
TOOLS = LAB/'tools'; TOOLS.mkdir(parents=True); (TOOLS/'first.exe').write_bytes(b'x')
TOOLS2 = LAB/'tools2'; TOOLS2.mkdir(); (TOOLS2/'labtool.cmd').write_text('@echo real\r\n')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'VIRTUAL_ENV'}
env['PATH'] = os.pathsep.join([FAKE, str(TOOLS), str(TOOLS2), env['PATH']])
def sh(cmd, cwd, check=False):
    r = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd,str))
    if check and r.returncode: raise SystemExit(f'{cmd}: {r.stdout[-1500:]}{r.stderr[-1500:]}')
    return r
def make(n, files, *setup):
    r = LAB/n
    for f,t in {'phase.toml':'live_check_cmd = "exit 0"\n', **files}.items():
        p = r/f; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(t, encoding='utf-8', newline='\n')
    for c in setup: sh(c, r, True)
    for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','s']): sh(['git',*a], r, True)
    return r
class P:
    def __init__(s, n, root): s.n, s.root, s.out = n, root, []
    def run(s, *a):
        r = sh([EXE,'--json','test-changed',*a], s.root)
        try: d = json.loads(r.stdout)
        except Exception: d = {'raw': r.stdout[-1500:]+r.stderr[-2500:]}
        s.d = d.get('data') if isinstance(d.get('data'), dict) else {}
        s.raw = d; s.code = r.returncode; s.err = r.stderr
        s.sel = {u['id']: u.get('reason') for u in s.d.get('selected') or []}
        return s
    def ok(s, name, cond, info=None):
        s.out.append(f"{'ok  ' if cond else 'FAIL'} {s.n} - {name}" + ('' if cond else f' :: {str(info if info is not None else (s.sel, s.raw))[:2500]}'))
    def info(s, text): s.out.append(f'     {s.n} - {text}')
    def edit(s, f, text='\n# changed\n'):
        p = s.root/f; p.write_text((p.read_text(encoding='utf-8') if p.exists() else '') + text, encoding='utf-8', newline='\n')

def flat(n, pytest):
    names = 'abcdef'
    files = {'.gitignore':'__pycache__/\n.pytest_cache/\n.venv/\nout/\n*.egg-info/\n','README.md':'hi\n','TODO.md':'x\n','mod.py':'X = 1\n',
     'pyproject.toml':f'[project]\nname = "flat"\nversion = "0.1.0"\nrequires-python = ">=3.11"\ndependencies = []\n[dependency-groups]\ndev = ["{pytest}"]\n[tool.uv]\npackage = false\n[tool.pytest.ini_options]\npythonpath = ["."]\n',
     'out/keep.txt':'x\n','tests/conftest.py':'import pytest\n@pytest.fixture\ndef one():\n    return 1\n',
     'tests/test_reads.py':'import pathlib\ndef test_r():\n    assert "def" in (pathlib.Path(__file__).parent/"test_a.py").read_text()\n',
     'tests/test_kill.py':'import subprocess, sys, pytest\ndef test_k():\n    for _ in range(10):\n        with pytest.raises(subprocess.TimeoutExpired):\n            subprocess.run([sys.executable, "-c", "import time; time.sleep(5)"], timeout=0.001)\n',
     **{f'tests/test_{c}.py':f'import mod\ndef test_{c}(one):\n    assert mod.X == one\n' for c in names},
     **{f'tests/test_w{i}.py':f'import pathlib, time\ndef test_w():\n    p = pathlib.Path(__file__).parent.parent/"out"/"same.txt"\n    p.parent.mkdir(exist_ok=True)\n    for i in range(20):\n        p.write_text("{i}" * (i + 1)); time.sleep(0.05)\n' for i in (1,2)}}
    p = P(n, make(n, files, 'uv sync -q'))
    p.run('--all'); p.ok('the full run passes', p.code == 0)
    w = [x for x in p.d.get('warnings') or [] if 'one at a time' in x]; text = ' '.join(w)
    p.info(f'warnings: {w}')
    p.ok('#60 .venv/.lock is no clash', '.lock' not in text, w)
    p.ok('#52 the real clash is named', 'same.txt' in text and 'test_w' in text or 'same.txt' in text, p.d.get('warnings'))
    p.run(); p.ok('#63 the second run picks nothing (kill test too)', p.code == 0 and not p.sel)
    p.edit('tests/test_a.py'); p.run(); p.ok('#59 a changed test file picks itself and its reader', p.code == 0 and set(p.sel) == {'python:tests/test_a.py','python:tests/test_reads.py'})
    p.edit('README.md'); p.edit('TODO.md'); p.run(); p.ok('#59 README and TODO pick nothing', not p.sel)
    p.edit('mod.py'); p.run(); p.ok('a changed module picks its importers', set(p.sel) == {f'python:tests/test_{c}.py' for c in names})
    p.edit('tests/conftest.py'); p.run('--dry-run'); p.ok('a changed conftest picks every file', len(p.sel) == 10)
    p.run(); p.edit('tests/test_new.py','def test_n():\n    pass\n'); p.run(); p.ok('a new test file runs', 'python:tests/test_new.py' in p.sel); p.info(f'new file picks {len(p.sel)} of 11 (T-375 makes this smaller)')
    p.run('--audit'); p.ok('the audit misses nothing', p.code == 0 and not p.d.get('missed'))
    return p.out

def js(n):
    t = lambda c: f'import {{ test, expect }} from "vitest";\nimport {{ a }} from "./a.js";\ntest("{c}", () => {{ expect(a).toBe(1); }});\n'
    p = P(n, make(n, {'.gitignore':'node_modules/\n','package.json':'{"name":"js-lab","private":true,"type":"module"}\n','src/a.js':'export const a = 1;\n','src/x.test.js':t('x'),'src/y.test.js':t('y'),
      'src/z.test.js':'import { test, expect } from "vitest";\nimport { execSync } from "node:child_process";\ntest("z", () => { expect(execSync("labtool", { encoding: "utf8" })).toContain("real"); });\n'}, 'npm install --no-audit --no-fund --silent -D vitest@4.1.12'))
    p.run('--all'); p.ok('the full run passes', p.code == 0)
    p.run(); p.ok('the second run picks nothing', p.code == 0 and not p.sel)
    (TOOLS/'phase.old.exe').write_bytes(b'y'); (TOOLS/'first.exe').write_bytes(b'zz'); p.run(); p.ok('#65 a program added to a PATH folder picks nothing', not p.sel)
    (TOOLS/'first.exe').unlink(); p.run(); p.ok('#65 a program removed from it picks nothing', not p.sel)
    (TOOLS/'labtool.cmd').write_text('@echo real too\r\n'); p.run(); p.ok('#65 the same name earlier in PATH picks its user', p.code == 0 and set(p.sel) == {'js:src/z.test.js'}); p.info(str(p.sel))
    p.run('--audit'); p.ok('the audit misses nothing', p.code == 0 and not p.d.get('missed'))
    return p.out

def dart(n):
    t = lambda c: f"import 'package:flutter_test/flutter_test.dart';\nimport 'package:fl/{c}.dart';\nvoid main() {{ test('{c}', () {{ expect({c}, 1); }}); }}\n"
    names = 'abcd'
    p = P(n, make(n, {'.gitignore':'.dart_tool/\nbuild/\n.flutter-plugins*\n','pubspec.yaml':'name: fl\nenvironment:\n  sdk: ">=3.0.0 <4.0.0"\ndependencies:\n  flutter:\n    sdk: flutter\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n',
      **{f'lib/{c}.dart':f'const {c} = 1;\n' for c in names}, **{f'test/{c}_test.dart':t(c) for c in names},
      'test/reads_test.dart':"import 'dart:io';\nimport 'package:flutter_test/flutter_test.dart';\nvoid main() { test('r', () { expect(File('lib/a.dart').readAsStringSync(), contains('const')); }); }\n"}, 'flutter pub get --offline'))
    p.run('--all'); p.ok('the full run passes', p.code == 0)
    p.run(); p.ok('the second run picks nothing', p.code == 0 and not p.sel)
    p.edit('test/b_test.dart','\n// changed\n'); p.run(); p.ok('#61 a changed test file picks only itself', p.code == 0 and set(p.sel) == {'dart:test/b_test.dart'})
    p.edit('lib/a.dart','\n// changed\n'); p.run(); p.ok('a changed source picks its importer and its reader', set(p.sel) == {'dart:test/a_test.dart','dart:test/reads_test.dart'})
    p.run('--audit'); p.ok('the audit misses nothing', p.code == 0 and not p.d.get('missed'))
    return p.out

def toolong(n):
    p = P(n, make(n, {'phase.toml':'live_check_cmd = "exit 0"\n[test_select]\npython_runner = "python -m pytest '+'-q '*14000+'"\n','pytest.ini':'[pytest]\n','.gitignore':'__pycache__/\n.pytest_cache/\n','test_a.py':'def test_a(): pass\n','test_b.py':'def test_b(): pass\n'}))
    p.run('--all'); res = p.d.get('results') or []; w = p.d.get('warnings') or []
    p.ok('#66 every unit has a failed result, the run ends normally', p.code == 1 and len(res) == 2 and not p.d.get('units_without_result'))
    p.ok('#66 the warning is short', any('could not be started' in x for x in w) and all(len(x) < 700 for x in w), w); p.info(str(w)[:500])
    return p.out

t0 = time.time(); bad = 0
jobs = [(flat,'py9','pytest>=9'),(flat,'py7','pytest<8'),(js,'js'),(dart,'dart'),(toolong,'toolong')]
only = sys.argv[3:]
with ThreadPoolExecutor(3) as ex:
    fs = [(j[1], ex.submit(*j)) for j in jobs if not only or j[1] in only]
    for n, f in fs:
        try: lines = f.result()
        except BaseException as e: lines = [f'FAIL {n} - {type(e).__name__}: {e}'[:3000]]
        for l in lines: bad += l.startswith('FAIL'); print(l, flush=True)
print('FAILED' if bad else 'ALL OK', bad, f'{time.time()-t0:.0f}s'); sys.exit(bad > 0)
