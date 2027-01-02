"""The live check of phase: run.py <phase.exe>. Every script here lets phase run the tests of small real
projects and changes them. All scripts run at the same time, each in a new folder; prints one PHASE-STEP each.

The scripts run inside one `phase run test` of an empty project: the whole live check takes one turn in the
queue of this PC, and the runs of the samples share it instead of waiting for each other."""
import json, os, pathlib, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

HERE = pathlib.Path(__file__).resolve().parent
EXE = str(pathlib.Path(sys.argv[1]).resolve())
TOKEN = 'PHASE_QUEUE_TOKEN'
SCRIPTS = ['rust_inputs.py', 'missed_tests.py', 'same_tests.py', 'projects.py', 'clashes.py', 'flutter_hooks.py', 'rust_workspace.py', 'land_cache.py', 'new_files.py', 'repeat.py', 'environment.py', 'queue_order.py']
COMMANDS = [['version'], ['status', '--json'], ['hooks', 'status'], ['model', '--help'], ['queue', '--json']]
# phase asks `todo` and `dossier` whether the repository is set up; the samples have neither.
TOOL = r'''fn main() { println!("{{\"ok\":true,\"data\":{{\"running_version\":\"99.0.0\",\"tasks\":[],\"count\":0}}}}"); }'''


def step(name, run):
    start = time.time()
    ok, text = run()
    return name, ok, time.time() - start, text


def commands():
    for args in COMMANDS:
        r = subprocess.run([EXE, *args], cwd=HERE.parent, capture_output=True, text=True, encoding='utf-8')
        if r.returncode:
            return False, f'phase {" ".join(args)}: exit {r.returncode}\n{r.stdout}{r.stderr}'
    return True, ''


def script(name, lab, env):
    r = subprocess.run([sys.executable, HERE / name, EXE, lab / name[:-3]], env=env, capture_output=True, text=True,
                       encoding='utf-8', errors='replace')
    return r.returncode == 0, r.stdout + r.stderr[-3000:]


def scripts(lab):
    """The part inside the turn: all scripts at once."""
    env = {**os.environ, 'LIVE_TOOLS': str(lab / 'tools'), 'PYTHONIOENCODING': 'utf-8'}
    with ThreadPoolExecutor(len(SCRIPTS) + 1) as pool:
        jobs = [pool.submit(step, 'commands', commands)]
        jobs += [pool.submit(step, name[:-3], lambda name=name: script(name, lab, env)) for name in SCRIPTS]
        results = [job.result() for job in jobs]
    (lab / 'results.json').write_text(json.dumps(results), encoding='utf-8')


def take_turn(lab):
    """Runs `scripts` in one turn of the queue."""
    root = lab / 'turn'
    root.mkdir()
    inside = subprocess.list2cmdline([sys.executable, str(HERE / 'run.py'), EXE, str(lab)])
    (root / 'phase.toml').write_text(f"test_cmd = '{inside}'\nlive_check_cmd = 'exit 0'\n", encoding='utf-8')
    env = {k: v for k, v in os.environ.items() if not k.startswith('PHASE_') or k == TOKEN}
    env['PATH'] = str(lab / 'tools') + os.pathsep + env['PATH']
    for args in (['git', 'init', '-q', '-b', 'main'], ['git', 'config', 'user.email', 't@example.com'],
                 ['git', 'config', 'user.name', 'T'], [EXE, 'hooks', 'install'], ['git', 'add', '-A'],
                 ['git', 'commit', '-qm', 'start'], [EXE, 'start'], [EXE, 'advance'], [EXE, 'run', 'test']):
        r = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True, encoding='utf-8', errors='replace')
        if r.returncode:
            break
    return r


def main():
    # The short name of the temporary folder is a path of its own for some tools; its files are no test inputs either.
    base = pathlib.Path(os.environ.get('PHASE_LIVE_DIR') or pathlib.Path(HERE.anchor) / 'tmp')
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='phase-live-', dir=base, ignore_cleanup_errors=True) as folder:
        lab = pathlib.Path(folder)
        tools = lab / 'tools'
        tools.mkdir()
        (tools / 'tool.rs').write_text(TOOL, encoding='utf-8')
        subprocess.run(['rustc', '-o', tools / 'todo.exe', tools / 'tool.rs'], check=True)
        shutil.copy(tools / 'todo.exe', tools / 'dossier.exe')
        turn = take_turn(lab)
        if turn.returncode or not (lab / 'results.json').exists():
            print(turn.stdout[-3000:] + turn.stderr[-3000:])
            return True
        results = json.loads((lab / 'results.json').read_text(encoding='utf-8'))
    for name, ok, seconds, text in results:
        bad = [line for line in text.splitlines() if not line.startswith(('ok ', '   '))]
        print(f'--- {name}\n' + (text if not ok else '\n'.join(bad)))
    for name, ok, seconds, _ in results:
        print(f'PHASE-STEP {name} {"ok" if ok else "failed"} {seconds:.1f}')
    return any(not ok for _, ok, _, _ in results)


if len(sys.argv) > 2:
    scripts(pathlib.Path(sys.argv[2]))
else:
    sys.exit(main())
