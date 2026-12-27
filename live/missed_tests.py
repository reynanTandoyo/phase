"""Hunt for missed tests in Python, JS and Dart: change one thing at a time, compare with what must run. missed_tests.py <phase.exe> <new folder>"""
import json, os, pathlib, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'VIRTUAL_ENV'}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
def lab(n, files, setup, steps):
    R, out = LAB/n, []
    for f,t in {'phase.toml':'live_check_cmd = "exit 0"\n',**files}.items(): p = R/f; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(t, newline='\n')
    sh = lambda c: subprocess.run(c, cwd=R, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(c,str))
    for c in setup:
        r = sh(c)
        if r.returncode: return [f'FAIL {n} setup {c}: {r.stdout[-800:]}{r.stderr[-800:]}']
    for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','s']): sh(['git',*a])
    def run(*a):
        r = sh([EXE,'--json','test-changed',*a])
        try: d = json.loads(r.stdout)
        except Exception: return 99, {}, {'raw':r.stdout[-900:]+r.stderr[-900:]}
        return r.returncode, {u['id'].split(':',1)[1].split('/')[-1].split('.')[0]: u.get('reason') for u in (d.get('data') or {}).get('selected') or []}, d
    c,s,d = run('--all'); out.append(f"{'ok  ' if c==0 else 'FAIL'} {n} all {sorted(s)}" + ('' if c==0 else str(d)[:1500])); c,s,d = run(); out.append(f"{'ok  ' if not s else 'FAIL'} {n} second {s}")
    for f,t,want in steps:
        p = R/f; p.parent.mkdir(parents=True, exist_ok=True)
        if t is None: p.unlink()
        else: p.write_text((p.read_text() if p.exists() else '') + t, newline='\n')
        c,s,d = run(); miss, extra = set(want) - set(s), set(s) - set(want)
        out.append(f"{'MISS' if miss else 'ok  ' if c==0 else 'FAIL'} {n} {f} exit {c} missing {sorted(miss)} extra {sorted(extra)}")
    c,s,d = run('--audit'); out.append(f"{'ok  ' if c==0 else 'FAIL'} {n} audit {(d.get('data') or {}).get('missed')}")
    return out
py = ({'pyproject.toml':'[tool.pytest.ini_options]\npythonpath = ["src"]\n','.gitignore':'__pycache__/\n.pytest_cache/\n','src/pkg/__init__.py':'','src/pkg/m.py':'import importlib\nX = 1\ndef plug():\n    return importlib.import_module("pkg.plug").P\n','src/pkg/plug.py':'P = 1\n','src/pkg/data/d.json':'{"a": 1}\n',
 'tests/conftest.py':'import pytest\npytest_plugins = ["fix"]\n','fix.py':'import pytest\n@pytest.fixture\ndef one():\n    return 1\n',
 'tests/test_plug.py':'from pkg.m import plug\ndef test_p():\n    assert plug() == 1\n','tests/test_data.py':'import importlib.resources as r\ndef test_d():\n    assert "a" in r.files("pkg").joinpath("data/d.json").read_text()\n','tests/test_fix.py':'def test_f(one):\n    assert one == 1\n',
 'tests/test_sub.py':'import subprocess, sys\ndef test_s():\n    subprocess.run([sys.executable, "tool.py"], check=True)\n','tool.py':'import helper\n','helper.py':'H = 1\n','tests/test_opt.py':'import os\ndef test_o():\n    assert os.path.exists("maybe.txt") in (True, False)\n','tests/test_glob.py':'import glob\ndef test_g():\n    assert glob.glob("cases/*.txt")\n','cases/a.txt':'1\n'},
 [], [('src/pkg/plug.py','# c\n',['test_plug']),('src/pkg/data/d.json',' \n',['test_data']),('fix.py','# c\n',['test_fix']),('helper.py','# c\n',['test_sub']),('maybe.txt','1\n',['test_opt']),('cases/b.txt','1\n',['test_glob']),('cases/b.txt',None,['test_glob']),('pyproject.toml','# c\n',['test_plug','test_data','test_fix','test_sub','test_opt','test_glob'])])
T = lambda body, imp='': 'import { test, expect } from "vitest";\n'+imp+'\ntest("t", async () => { '+body+' });\n'
js = ({'.gitignore':'node_modules/\n','package.json':'{"name":"root","private":true,"type":"module","workspaces":["packages/*"]}\n','packages/lib/package.json':'{"name":"@x/lib","version":"1.0.0","type":"module","main":"index.js"}\n','packages/lib/index.js':'export { v } from "./deep.js";\n','packages/lib/deep.js':'export const v = 1;\n','.env.test':'VITE_A=1\n','tsconfig.json':'{"compilerOptions":{"target":"es2022"}}\n',
 'src/t.ts':'export enum E { A = 1 }\n','src/style.txt':'.a { color: red; }\n','src/part.css':'.b { color: red; }\n','test/lib.test.js':T('expect(v).toBe(1);','import { v } from "@x/lib";'),'test/env.test.js':T('expect(import.meta.env.VITE_A).toBeTruthy();'),'test/ts.test.ts':T('expect(E.A).toBe(1);','import { E } from "../src/t";'),
 'test/css.test.js':T('expect(css).toContain("a");','import css from "../src/style.txt?raw";'),'test/glob.test.js':T('expect(Object.keys(m).length).toBeGreaterThan(0);','const m = import.meta.glob("../cases/*.json");'),'cases/a.json':'{}\n','test/snap.test.js':T('expect({ a: 1 }).toMatchSnapshot();'),'test/__snapshots__/snap.test.js.snap':'// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html\n\nexports[`t 1`] = `\n{\n  "a": 1,\n}\n`;\n'},
 ['npm install --no-audit --no-fund --silent -D vitest@5'], [('packages/lib/deep.js','// c\n',['lib']),('.env.test','VITE_B=1\n',['env']),('src/t.ts','// c\n',['ts']),('src/style.txt','more\n',['css']),('cases/b.json','{}\n',['glob']),('cases/a.json','\n',[]),('test/__snapshots__/snap.test.js.snap','\n',['snap']),('.env.test.local','VITE_C=1\n',['env']),('tsconfig.json','\n',['ts']),('packages/lib/package.json','\n',['lib'])])
D = lambda body, imp='': "import 'package:flutter_test/flutter_test.dart';\n"+imp+"\nvoid main() { test('t', () { "+body+" }); }\n"
dart = ({'.gitignore':'.dart_tool/\nbuild/\n','pubspec.yaml':'name: fl\nenvironment:\n  sdk: ">=3.0.0 <4.0.0"\ndependencies:\n  flutter:\n    sdk: flutter\n  loc:\n    path: loc\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\nflutter:\n  assets:\n    - assets/\n','loc/pubspec.yaml':'name: loc\nenvironment:\n  sdk: ">=3.0.0 <4.0.0"\n','loc/lib/loc.dart':"export 'src/x.dart';\n",'loc/lib/src/x.dart':'const x = 1;\n','assets/a.txt':'1\n','lib/a.dart':"part 'a.g.dart';\nconst a = g;\n",'lib/a.g.dart':"part of 'a.dart';\nconst g = 1;\n",
 'test/loc_test.dart':D('expect(x, 1);',"import 'package:loc/loc.dart';"),'test/part_test.dart':D('expect(a, 1);',"import 'package:fl/a.dart';"),'test/dir_test.dart':D("expect(Directory('assets').listSync().isNotEmpty, true);","import 'dart:io';"),'test/flutter_test_config.dart':"import 'dart:async';\nFuture<void> testExecutable(FutureOr<void> Function() main) async { await main(); }\n",
 'test/asset_test.dart':"import 'package:flutter/services.dart';\nimport 'package:flutter_test/flutter_test.dart';\nvoid main() { TestWidgetsFlutterBinding.ensureInitialized(); test('t', () async { expect(await rootBundle.loadString('assets/a.txt'), isNotEmpty); }); }\n"},
 ['flutter pub get --offline'], [('loc/lib/src/x.dart','// c\n',['loc_test']),('lib/a.g.dart','// c\n',['part_test']),('assets/a.txt','2\n',['asset_test']),('assets/b.txt','2\n',['dir_test']),('test/flutter_test_config.dart','// c\n',['loc_test','part_test','dir_test','asset_test']),('pubspec.yaml','# c\n',['loc_test','part_test','dir_test','asset_test'])])
bad = 0
with ThreadPoolExecutor(3) as ex:
    for lines in ex.map(lambda a: lab(*a), [('py',*py),('js',*js),('dart',*dart)]):
        for l in lines: bad += l[:4] in ('MISS','FAIL'); print(l, flush=True)
print('BAD' if bad else 'ALL OK', bad); sys.exit(bad > 0)
