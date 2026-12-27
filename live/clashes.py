"""Real cargo and real Vitest run side by side and need no marks (GitHub #70, #71). clashes.py <phase.exe> <new folder>"""
import json, os, pathlib, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'VIRTUAL_ENV'}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
env['PYTHONDONTWRITEBYTECODE'] = '1'

class Wrong(Exception): pass

def sh(cmd, cwd):
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace', shell=isinstance(cmd,str))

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

def preview(root, stack, count):
    """No unit of the preview runs one at a time."""
    units = phase(root, '--all', '--dry-run')['selected']
    if sum(u['id'].startswith(stack) for u in units) != count:
        raise Wrong(f'expected {count} {stack} units: {[u["id"] for u in units]}')
    marked = {u['id']: u['one_at_a_time'] for u in units if u['one_at_a_time']}
    if marked: raise Wrong(f'one at a time: {marked}')

def cargo():
    root = LAB/'cargo'
    test = 'import subprocess\nimport pytest\n\n@pytest.fixture(autouse=True)\ndef built():\n    subprocess.run(["cargo", "build", "--offline", "--manifest-path", "crate/Cargo.toml"], check=True)\n\ndef test_built():\n    pass\n'
    make(root, {
        '.gitignore':'target/\n__pycache__/\n.pytest_cache/\n',
        'pytest.ini':'[pytest]\n',
        'crate/Cargo.toml':'[package]\nname = "small"\nversion = "0.1.0"\nedition = "2021"\n\n[workspace]\n',
        'crate/src/main.rs':'fn main() {}\n',
        **{f'test_{n}.py': test for n in 'abc'},
    }, [['cargo','build','--offline','--manifest-path','crate/Cargo.toml']])
    d = phase(root, '--all')
    if d['clashes']: raise Wrong(f'clashes: {d["clashes"]}')
    preview(root, 'python:', 3)

def vitest():
    root, pids = LAB/'vitest', LAB/'pids'
    pids.mkdir(parents=True)
    def config(pool):
        return ('import { mkdirSync, writeFileSync } from "node:fs";\n'
                'import { defineConfig } from "vitest/config";\n'
                'const meta = { name: "meta", configResolved() { mkdirSync("cache", { recursive: true }); writeFileSync("cache/meta.json", "{}\\n"); } };\n'
                f'export default defineConfig({{ plugins: [meta], test: {{ pool: "{pool}" }} }});\n')
    # Each file notes the process that started its worker, in a file of its own: the files of one call share it.
    test = lambda n: ('import { test } from "vitest";\nimport { writeFileSync } from "node:fs";\n'
                      f'test("t", () => {{ writeFileSync("{(pids/str(n)).as_posix()}", String(process.ppid)); }});\n')
    make(root, {
        '.gitignore':'node_modules/\ncache/\n',
        'package.json':'{"name":"clashes","private":true,"type":"module"}\n',
        'vitest.config.js': config('vmThreads'),
        **{f't{n}.test.js': test(n) for n in range(4)},
    }, ['npm install --no-audit --no-fund --silent -D vitest@5'])
    d = phase(root, '--all')
    if not any(c['path'].endswith('cache/meta.json') for c in d['clashes']):
        raise Wrong(f'vmThreads: the files are not marked: {d["clashes"]}')
    write(root, {'vitest.config.js': config('forks')})
    for p in pids.iterdir(): p.unlink()
    d = phase(root, '--all')
    calls = {p.name: p.read_text() for p in pids.iterdir()}
    if len(calls) != 4 or len(set(calls.values())) != 1: raise Wrong(f'forks: not one call for the four files: {calls}')
    preview(root, 'js:', 4)

def sample(run):
    try: run()
    except Exception as e: return f'FAIL {run.__name__} {e}'.replace('\n', ' | ')
    return f'ok   {run.__name__}'

bad = 0
with ThreadPoolExecutor(2) as ex:
    for line in ex.map(sample, [cargo, vitest]):
        bad += line.startswith('FAIL'); print(line, flush=True)
print('BAD' if bad else 'ALL OK', bad); sys.exit(bad > 0)
