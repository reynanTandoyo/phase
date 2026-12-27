"""Real Flutter with a build hook: its own notes select no test, a new library does (GitHub #72). flutter_hooks.py <phase.exe> <new folder>"""
import json, os, pathlib, shutil, subprocess, sys
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'VIRTUAL_ENV'}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
env['PYTHONDONTWRITEBYTECODE'] = '1'

class Wrong(Exception): pass

def sh(cmd, cwd, extra=None):
    return subprocess.run(cmd, cwd=cwd, env={**env, **(extra or {})}, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd,str))

def write(root, files):
    for rel, text in files.items():
        p = root / rel; p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding='utf-8', newline='\n')

def make(root, files, setup):
    write(root, {'phase.toml':'live_check_cmd = "exit 0"\n', **files})
    git = [['git',*a] for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','start'])]
    for c in [*setup, *git]:
        r = sh(c, root)
        if r.returncode: raise Wrong(f'setup {c}: {r.stdout[-800:]}{r.stderr[-800:]}')

def phase(root, *a):
    r = sh([EXE,'--json','test-changed',*a], root)
    try:
        d = json.loads(r.stdout)
        if r.returncode == 0: return d['data']
    except Exception: pass
    raise Wrong(f'test-changed {" ".join(a)}: exit {r.returncode} {r.stdout[-1500:]}{r.stderr[-800:]}')

def preview(root):
    """The test files that the next run would select, by their names without folder and ending."""
    return {u['id'].split(':',1)[1].split('/')[-1].split('.')[0]: u.get('reason') for u in phase(root, '--dry-run')['selected']}

ROOT = LAB/'app'

def library(number):
    """nat.dll returns `number`. It is built outside the sample, so that only the dll itself changes there."""
    source, built = LAB/'native'/'nat.rs', LAB/'native'/'nat.dll'
    write(source.parent, {source.name: f'#[no_mangle]\npub extern "C" fn nat_number() -> i32 {{\n    {number}\n}}\n'})
    r = sh(['rustc','--crate-type','cdylib','-o',str(built),str(source)], source.parent)
    if r.returncode: raise Wrong(f'rustc: {r.stdout[-800:]}{r.stderr[-800:]}')
    target = ROOT/'nat'/'native'/'nat.dll'
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, target)

HOOK = """import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';

void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) return;
    final source = input.packageRoot.resolve('native/nat.dll');
    final target = input.outputDirectory.resolve('nat.dll');
    await File.fromUri(source).copy(target.toFilePath());
    output.assets.code.add(CodeAsset(
      package: input.packageName,
      name: 'nat.dart',
      linkMode: DynamicLoadingBundled(),
      file: target,
    ));
    output.dependencies.add(source);
  });
}
"""

def setup():
    test = lambda body, imp='': "import 'package:flutter_test/flutter_test.dart';\n" + imp + "\nvoid main() { test('t', () { " + body + " }); }\n"
    library(1)
    make(ROOT, {
        '.gitignore':'.dart_tool/\nbuild/\n.flutter-plugins-dependencies\n',
        'pubspec.yaml':'name: app\nenvironment:\n  sdk: ">=3.10.0 <4.0.0"\ndependencies:\n  flutter:\n    sdk: flutter\n  nat:\n    path: nat\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n',
        'nat/pubspec.yaml':'name: nat\nenvironment:\n  sdk: ">=3.10.0 <4.0.0"\ndependencies:\n  code_assets: ^2.2.0\n  hooks: ^2.2.0\n',
        'nat/hook/build.dart': HOOK,
        'nat/lib/nat.dart':"import 'dart:ffi';\n\n@Native<Int32 Function()>(symbol: 'nat_number')\nexternal int natNumber();\n",
        'test/nat_test.dart': test('expect(natNumber(), greaterThanOrEqualTo(1));', "import 'package:nat/nat.dart';\n"),
        'test/other_test.dart': test('expect(1 + 1, 2);'),
    }, ['flutter pub get --offline'])

def direct():
    """flutter test outside phase, with a PATH that differs from the one of the last call."""
    empty = LAB/'empty' # outside the project: a new folder in it is a real change
    empty.mkdir(exist_ok=True)
    r = sh('flutter test test/nat_test.dart', ROOT, {'PATH': env['PATH'] + os.pathsep + str(empty)})
    if r.returncode: raise Wrong(f'flutter test: exit {r.returncode} {r.stdout[-1500:]}{r.stderr[-800:]}')

def hashes():
    """The hashes of environment variables that Flutter keeps for the hook of nat."""
    found = (ROOT/'.dart_tool'/'hooks_runner'/'nat').rglob('dependencies.dependencies_hash_file.json')
    return {p: p.read_bytes() for p in found}

def nothing_changed():
    setup()
    phase(ROOT, '--all')
    # Now Flutter reuses the result of the hook, so the tests read its notes instead of writing them.
    phase(ROOT, '--all')
    s = preview(ROOT)
    if s: raise Wrong(f'selected after two runs: {s}')
    return ''

def flutter_notes():
    before = hashes()
    if not before: raise Wrong('no hash file of the hook of nat: the check cannot fail')
    direct()
    after = hashes()
    if all(after.get(p) == data for p, data in before.items()):
        raise Wrong('the direct call left the hash file as it was: the check cannot fail')
    s = preview(ROOT)
    if s: raise Wrong(f'selected after a direct flutter test: {s}')
    return ''

def new_library():
    library(2)
    if 'nat_test' in preview(ROOT): return 'selected by the preview at once'
    direct()
    s = preview(ROOT)
    if 'nat_test' not in s: raise Wrong(f'nat_test is not selected, also after a direct flutter test: {s}')
    return 'selected only after a direct flutter test'

bad = 0
# Each check starts from what the one before it left, so the first wrong one ends the script.
for check in (nothing_changed, flutter_notes, new_library):
    try: print(f'ok   {check.__name__} {check()}', flush=True)
    except Exception as e:
        bad = 1
        print(f'FAIL {check.__name__} {e}'.replace('\n', ' | '), flush=True)
        break
print('BAD' if bad else 'ALL OK', bad); sys.exit(bad)
