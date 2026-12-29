"""Real pytest and Flutter: new pytest files, Flutter's own files and pubspec version lines. new_files.py <phase.exe> <new folder>"""
import json, os, pathlib, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'VIRTUAL_ENV'}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
env['PYTHONDONTWRITEBYTECODE'] = '1'

class Wrong(Exception): pass

def sh(cmd, cwd, extra=None):
    return subprocess.run(cmd, cwd=cwd, env={**env, **(extra or {})}, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd, str))

def write(root, files):
    for rel, text in files.items():
        p = root / rel; p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding='utf-8', newline='\n')

def make(root, files, setup, extra=None):
    write(root, {'phase.toml':'live_check_cmd = "exit 0"\n', **files})
    git = [['git',*a] for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','start'])]
    for c in [*setup, *git]:
        r = sh(c, root, extra)
        if r.returncode: raise Wrong(f'setup {c}: {r.stdout[-800:]}{r.stderr[-800:]}')

def phase(root, *a, extra=None):
    r = sh([EXE,'--json','test-changed',*a], root, extra)
    try:
        d = json.loads(r.stdout)
        if r.returncode == 0: return d['data']
    except Exception: pass
    raise Wrong(f'test-changed {" ".join(a)}: exit {r.returncode} {r.stdout[-1500:]}{r.stderr[-800:]}')

def names(data):
    """The selected test files of a test-changed response, by their names without folder and ending."""
    return {u['id'].split(':',1)[1].split('/')[-1].split('.')[0]: u.get('reason') for u in (data.get('selected') or [])}

def preview(root, extra=None):
    return names(phase(root, '--dry-run', extra=extra))

PY = LAB/'py'

def py_setup():
    make(PY, {
        '.gitignore':'__pycache__/\n.pytest_cache/\n',
        'pyproject.toml':'[tool.pytest.ini_options]\npythonpath = ["src"]\n',
        'src/pkg/__init__.py':'',
        'src/pkg/mod.py':'import glob\n\nVALUE = 1\n\ndef unused():\n    return glob.glob("tests/*.py")\n',
        'tests/test_a.py':'from pkg.mod import VALUE\n\ndef test_a():\n    assert VALUE == 1\n',
        'tests/test_b.py':'from pathlib import Path\n\ndef test_b():\n    assert list(Path(__file__).parent.iterdir())\n',
    }, [])
    phase(PY, '--all')
    s = preview(PY)
    if s: raise Wrong(f'selected after --all: {s}')
    return ''

def py_new_test():
    write(PY, {'tests/test_c.py':'def test_c():\n    assert True\n'})
    s = names(phase(PY))
    if set(s) != {'test_b', 'test_c'}:
        raise Wrong(f'expected test_b and test_c, got {sorted(s)}: {s}')
    return ''

def py_conftest():
    write(PY, {'tests/conftest.py':'# shared fixtures\n'})
    s = names(phase(PY))
    if set(s) != {'test_a', 'test_b', 'test_c'}:
        raise Wrong(f'expected all tests, got {sorted(s)}: {s}')
    return ''

FL, HOME = LAB/'fl', LAB/'home'

def flutter_env():
    HOME.mkdir(parents=True, exist_ok=True)
    extra = {'USERPROFILE': str(HOME)}
    if 'HOME' in env:
        extra['HOME'] = str(HOME)
    if 'APPDATA' in env:
        extra['APPDATA'] = env['APPDATA']
    pub_cache = env.get('PUB_CACHE')
    if not pub_cache:
        local = env.get('LOCALAPPDATA')
        roaming = env.get('APPDATA')
        if local and (pathlib.Path(local)/'Pub'/'Cache').exists():
            pub_cache = str(pathlib.Path(local)/'Pub'/'Cache')
        elif roaming:
            pub_cache = str(pathlib.Path(roaming)/'Pub'/'Cache')
    if pub_cache:
        extra['PUB_CACHE'] = pub_cache
    return extra

PUBSPEC = """name: app
version: {version}
environment:
  sdk: ">=3.10.0 <4.0.0"
dependencies:
  flutter:
    sdk: flutter
dev_dependencies:
  flutter_test:
    sdk: flutter
flutter:
  assets:
{assets}"""

FL_ENV = {}

def fl_setup():
    FL_ENV.update(flutter_env())
    make(FL, {
        '.gitignore':'.dart_tool/\nbuild/\n.flutter-plugins-dependencies\n',
        'pubspec.yaml': PUBSPEC.format(version='1.0.0+1', assets='    - assets/a.txt\n'),
        'assets/a.txt':'1\n',
        'android/local.properties':'flutter.versionName=1.0.0\nflutter.versionCode=1\n',
        'test/plain_test.dart':"import 'package:flutter_test/flutter_test.dart';\n\nvoid main() {\n  test('t', () {\n    expect(1 + 1, 2);\n  });\n}\n",
        'test/reads_pubspec_test.dart':"import 'dart:io';\nimport 'package:flutter_test/flutter_test.dart';\n\nvoid main() {\n  test('t', () {\n    expect(File('pubspec.yaml').readAsStringSync(), contains('version:'));\n  });\n}\n",
    }, ['flutter pub get --offline'], FL_ENV)
    phase(FL, '--all', extra=FL_ENV)
    s = preview(FL, FL_ENV)
    if s: raise Wrong(f'selected after --all: {s}')
    return ''

def fl_local_properties():
    write(FL, {'android/local.properties':'flutter.versionName=1.0.0\nflutter.versionCode=2\n'})
    s = preview(FL, FL_ENV)
    if s: raise Wrong(f'selected after local.properties change: {s}')
    return ''

def fl_home_folder():
    (HOME/'extra').mkdir()
    s = preview(FL, FL_ENV)
    if s: raise Wrong(f'selected after new folder in home: {s}')
    return ''

def fl_pubspec_version():
    write(FL, {'pubspec.yaml': PUBSPEC.format(version='1.0.0+2', assets='    - assets/a.txt\n')})
    r = sh('flutter pub get --offline', FL, FL_ENV)
    if r.returncode: raise Wrong(f'flutter pub get: {r.stdout[-800:]}{r.stderr[-800:]}')
    s = preview(FL, FL_ENV)
    if set(s) != {'reads_pubspec_test'}:
        raise Wrong(f'expected only reads_pubspec_test, got {sorted(s)}: {s}')
    return ''

def fl_pubspec_asset():
    write(FL, {
        'assets/b.txt':'2\n',
        'pubspec.yaml': PUBSPEC.format(version='1.0.0+2', assets='    - assets/a.txt\n    - assets/b.txt\n'),
    })
    s = preview(FL, FL_ENV)
    if set(s) != {'plain_test', 'reads_pubspec_test'}:
        raise Wrong(f'expected both tests, got {sorted(s)}: {s}')
    return ''

def fl_version_stamp():
    flutter = shutil.which('flutter', path=env['PATH'])
    if not flutter: raise Wrong('flutter not found on PATH')
    stamp = pathlib.Path(flutter).resolve().parent/'cache'/'flutter_version_check.stamp'
    if not stamp.exists(): raise Wrong(f'stamp not found: {stamp}')
    data = phase(FL, '--explain', str(stamp), extra=FL_ENV)
    entries = data.get('explain') or []
    if not entries: raise Wrong(f'no explain entry for {stamp}: {data}')
    units = [u['id'] for e in entries for u in (e.get('units') or [])]
    if units: raise Wrong(f'stamp named by tests: {units}')
    return ''

def run_suite(checks):
    lines, bad = [], 0
    for check in checks:
        try: lines.append(f'ok   {check.__name__} {check()}'.rstrip())
        except Exception as e:
            bad = 1
            lines.append(f'FAIL {check.__name__} {e}'.replace('\n', ' | '))
            break
    return lines, bad

SUITES = (
    (py_setup, py_new_test, py_conftest),
    (fl_setup, fl_local_properties, fl_home_folder, fl_pubspec_version, fl_pubspec_asset, fl_version_stamp),
)

bad = 0
with ThreadPoolExecutor(len(SUITES)) as pool:
    for lines, failed in pool.map(run_suite, SUITES):
        bad |= failed
        for line in lines: print(line, flush=True)
print('BAD' if bad else 'ALL OK', bad); sys.exit(bad)
