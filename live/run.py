"""The live check of phase: run.py <phase.exe>. Every script here lets phase run the tests of small real
projects and changes them. All scripts run at the same time, each in a new folder; prints one PHASE-STEP each."""
import os, pathlib, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

HERE = pathlib.Path(__file__).resolve().parent
EXE = str(pathlib.Path(sys.argv[1]).resolve())
SCRIPTS = ['rust_inputs.py', 'missed_tests.py', 'same_tests.py', 'projects.py']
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


def main():
    # The short name of the temporary folder is a path of its own for some tools; its files are no test inputs either.
    base = pathlib.Path(os.environ.get('PHASE_LIVE_DIR') or pathlib.Path(HERE.anchor) / 'tmp')
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='phase-live-', dir=base, ignore_cleanup_errors=True) as folder:
        lab = pathlib.Path(folder)
        tools = lab / 'tools'
        tools.mkdir()
        (tools / 'tool.rs').write_text(TOOL, encoding='utf-8')
        for name in ('todo', 'dossier'):
            subprocess.run(['rustc', '-o', tools / f'{name}.exe', tools / 'tool.rs'], check=True)
        env = {**os.environ, 'LIVE_TOOLS': str(tools), 'PYTHONIOENCODING': 'utf-8'}
        with ThreadPoolExecutor(len(SCRIPTS) + 1) as pool:
            jobs = [pool.submit(step, 'commands', commands)]
            jobs += [pool.submit(step, name[:-3], lambda name=name: script(name, lab, env)) for name in SCRIPTS]
            results = [job.result() for job in jobs]
    for name, ok, seconds, text in results:
        bad = [line for line in text.splitlines() if not line.startswith(('ok ', '   '))]
        print(f'--- {name}\n' + (text if not ok else '\n'.join(bad)))
    for name, ok, seconds, _ in results:
        print(f'PHASE-STEP {name} {"ok" if ok else "failed"} {seconds:.1f}')
    return any(not ok for _, ok, _, _ in results)


sys.exit(main())
