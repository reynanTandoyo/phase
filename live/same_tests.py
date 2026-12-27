"""same_tests.py <phase.exe> <new folder>: phase runs the same tests as the project's own runner."""
import json, os, pathlib, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
subprocess.run([sys.executable, pathlib.Path(__file__).with_name('same_projects.py'), LAB], check=True)
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_'))}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
def sh(cmd, cwd):
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd,str))
def ran(n):
    p = LAB/f'{n}.ran'; l = sorted(p.read_text().split('\n')[:-1]) if p.exists() else []
    p.unlink(missing_ok=True); return l
def phase(n, *a):
    r = sh([EXE,'--json','test-changed',*a], LAB/n)
    try: d = json.loads(r.stdout)
    except Exception: d = {'ok':None,'data':{},'raw':r.stdout[-1500:]+r.stderr[-1500:]}
    if not isinstance(d.get('data'), dict): d['data'] = {}; d['stderr'] = r.stderr[-1500:]
    return r.returncode, d
def ids(d,k): return sorted(x['id'] for x in d['data'].get(k) or [])
def case(n, own, new_file, new_text, new_tag, touch, touch_ids):
    out = []
    def ok(name, cond, info=''): out.append((n, name, bool(cond), '' if cond else str(info)[:1800]))
    ran(n); r = sh(own, LAB/n); want = ran(n)
    ok('own runner passes', r.returncode == 0 and want, r.stdout[-900:]+r.stderr[-900:])
    c, d = phase(n,'--all'); got = ran(n)
    ok('--all runs the same tests', set(got) == set(want), {'missing':sorted(set(want)-set(got)),'extra':sorted(set(got)-set(want)),'d':d})
    ok('--all passes', c == 0, d)
    ok('--all runs each test once', len(got) == len(set(got)), got)
    if not n.startswith(('rust','ws')):  # cargo has no runner that phase asks for test files
        tf = d['data'].get('test_files') or []
        ok('the runner was asked, no error', tf and all(t['asked'] and t['current'] and not t['error'] for t in tf), tf)
    c, d = phase(n); tf = d['data'].get('test_files') or []
    doc = ['rust:demo:doc'] if n == 'rust' else []  # a doc unit whose doc tests ran always runs
    ok('second run picks nothing', c == 0 and ids(d,'selected') == doc and ran(n) == (['doc'] if doc else []), d)
    if n.startswith('rust'):
        ok('#64: the feature the crate turns on itself', 'test selfon' in want and 'test selfon' in got, got)
        ok('#58: left out target is named', [(t['target'],t['features']) for t in d['data'].get('left_out_targets') or []] == [('gated_off',['off'])], d['data'].get('left_out_targets'))
    ok('second run does not ask', all(not t['asked'] and t['current'] for t in tf), tf)
    p = LAB/n/new_file; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(new_text, encoding='utf-8', newline='\n')
    sh(['git','add','-A'], LAB/n); c, d = phase(n); got = ran(n)
    ok('a new test is found and run', c == 0 and new_tag in got, (got, d))
    out.append((n, 'info: a new test runs', True, f'{got}'))
    # A comment would leave a Rust test program as it is, and then it is skipped (T-403).
    more = {'.rs':'\n#[test]\nfn changed() {}\n','.py':'\n# changed\n'}.get(pathlib.Path(touch).suffix, '\n// changed\n')
    t = LAB/n/touch; s = t.read_text(encoding='utf-8'); t.write_text(s + more, encoding='utf-8', newline='\n')
    c, d = phase(n); sel = ids(d,'selected'); ran(n)
    ok('a change picks its unit', c == 0 and set(touch_ids) <= set(sel), (sel, d))
    out.append((n, 'info: picked after the change', True, f'{sel}'))
    c, d = phase(n,'--audit'); ran(n)
    ok('--audit misses nothing', c == 0 and not d['data'].get('missed'), d)
    return out
note = lambda n: (LAB/f'{n}.ran').as_posix()
jsbody = lambda n, tag, head: head + f'import {{ appendFileSync }} from "node:fs";\ntest("t", () => {{ appendFileSync("{note(n)}", "{tag}\\n"); }});\n'
V = 'import { test } from "vitest";\n'
cases = [
 ('rust','cargo test','tests/new.rs','#[test]\nfn n() { demo::note("test new"); }\n','test new','src/report.rs',['rust:demo:lib']),
 ('rust0','cargo test','tests/new.rs','#[test]\nfn n() { demo::note("test new"); }\n','test new','src/report.rs',['rust:demo:lib']),
 ('ws','cargo test --workspace','core/tests/new.rs','#[test]\nfn n() { wscore::note("test new"); }\n','test new','core/src/lib.rs',['rust:wscore:lib']),
 ('vitest4','npx vitest run','checks/new.check.js',jsbody('vitest4','checks/new.check.js',V),'checks/new.check.js','checks/deep/c.check.js',['js:checks/deep/c.check.js']),
 ('vitest5','npx vitest run','checks/new.check.js',jsbody('vitest5','checks/new.check.js',V),'checks/new.check.js','checks/deep/c.check.js',['js:checks/deep/c.check.js']),
 ('jest','npx jest','checks/new.check.js',jsbody('jest','checks/new.check.js',''),'checks/new.check.js','checks/deep/c.check.js',['js:checks/deep/c.check.js']),
 ('py','python -m pytest -q','pkg/plain2.py','def g():\n    """\n    >>> from noter import note\n    >>> note("pkg/plain2.py")\n    """\n','pkg/plain2.py','m.py',['python:m.py']),
]
bad = 0
with ThreadPoolExecutor(3) as ex:
    for res in ex.map(lambda c: case(*c), cases):
        for n, name, good, info in res:
            bad += not good; print(('ok  ' if good else 'FAIL'), n, '-', name, info, flush=True)
print('FAILED' if bad else 'ALL OK', bad); sys.exit(bad > 0)
