"""queue_order.py <phase.exe> <new folder>: priority ordering, expected times, and hanging test warnings with the real exe."""
import json, os, pathlib, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

EXE, LAB = str(pathlib.Path(sys.argv[1]).resolve()), pathlib.Path(sys.argv[2]).resolve()
if LAB.exists():
    sys.exit(f'{LAB} exists already')
LAB.mkdir(parents=True)

WAIT_LIMIT = 60
HANG_LIMIT = 200

# Remove all PHASE_* variables (including PHASE_QUEUE_TOKEN) so the real queue of this PC is never touched.
BASE = {k: v for k, v in os.environ.items() if not k.startswith('PHASE_') and k != 'VIRTUAL_ENV'}
if os.environ.get('LIVE_TOOLS'):
    BASE['PATH'] = os.pathsep.join([os.environ['LIVE_TOOLS'], BASE['PATH']])


class Wrong(Exception):
    pass


def queue_env(qdir):
    return {**BASE, 'PHASE_QUEUE_DIR': str(qdir)}


def write(root, files):
    for rel, text in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text.replace('\r\n', '\n'), encoding='utf-8', newline='\n')


def run_cmd(cmd, cwd, env, what, limit=WAIT_LIMIT):
    try:
        return subprocess.run(
            [str(c) for c in cmd], cwd=cwd, env=env,
            capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=limit,
        )
    except subprocess.TimeoutExpired as exc:
        raise Wrong(f'timed out after {limit}s waiting for: {what}') from exc


def must(cmd, cwd, env, what, limit=WAIT_LIMIT):
    r = run_cmd(cmd, cwd, env, what, limit)
    if r.returncode:
        raise Wrong(f'{what} ({cmd}): exit {r.returncode}\n{r.stdout[-1500:]}{r.stderr[-1500:]}')
    return r


def init_repo(root, env, files, accept=False):
    write(root, files)
    for args in (
        ['git', 'init', '-q', '-b', 'main'],
        ['git', 'config', 'user.email', 't@example.com'],
        ['git', 'config', 'user.name', 'T'],
        ['git', 'config', 'core.autocrlf', 'false'],
        ['git', 'add', '-A'],
        ['git', 'commit', '-qm', 'start'],
    ):
        must(args, root, env, f'init {root.name}')
    if accept:
        must([EXE, 'config', 'accept', '--reason', 'live check'], root, env, f'accept config {root.name}')


def wait_for(done, what, limit=WAIT_LIMIT, interval=0.1):
    end = time.time() + limit
    while time.time() < end:
        if done():
            return
        time.sleep(interval)
    if done():
        return
    raise Wrong(f'timed out after {limit}s waiting for: {what}')


def wait_proc(proc, what, limit=WAIT_LIMIT):
    try:
        return proc.wait(timeout=limit)
    except subprocess.TimeoutExpired as exc:
        proc.kill()
        proc.wait(timeout=5)
        raise Wrong(f'timed out after {limit}s waiting for: {what}') from exc


def queue_compute(env, cwd):
    r = run_cmd([EXE, '--json', 'queue'], cwd, env, 'phase queue --json')
    if r.returncode:
        raise Wrong(f'phase queue --json: exit {r.returncode} {r.stdout[-800:]}{r.stderr[-800:]}')
    data = json.loads(r.stdout or '{}').get('data') or {}
    return data.get('compute') or {}


def fmt(section, name, cond, info=''):
    return (f'ok   {section} - {name}' if cond else f'FAIL {section} - {name} :: {info}').replace('\n', ' | ')


def start_bg(cmd, cwd, env, log_prefix):
    out_path = pathlib.Path(f'{log_prefix}.out')
    err_path = pathlib.Path(f'{log_prefix}.err')
    out_f = out_path.open('w', encoding='utf-8', newline='\n')
    err_f = err_path.open('w', encoding='utf-8', newline='\n')
    proc = subprocess.Popen([str(c) for c in cmd], cwd=cwd, env=env, stdout=out_f, stderr=err_f)
    return proc, out_f, err_f, out_path, err_path


def close_bg(handles):
    for proc, out_f, err_f, _, _ in handles:
        if proc.poll() is None:
            proc.kill()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
        out_f.close()
        err_f.close()


HELPER = '''import pathlib, sys, time
mode = sys.argv[1]
if mode == 'hold':
    mark, go = pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
    mark.write_text('1', encoding='utf-8')
    end = time.time() + 60
    while not go.exists() and time.time() < end:
        time.sleep(0.05)
elif mode == 'record':
    log, name = pathlib.Path(sys.argv[2]), sys.argv[3]
    with log.open('a', encoding='utf-8', newline='\\n') as f:
        f.write(f'{name}\\n')
'''


def order():
    """Level 0 overtakes level 5 while a first project holds the compute lane."""
    out = []
    base = LAB / 'order'
    qenv = queue_env(LAB / 'queue-order')
    helper = base / 'helper.py'
    mark, go, order_log = base / 'p1.started', base / 'p1.go', base / 'order.log'
    write(base, {'helper.py': HELPER})

    p1, p2, p3 = base / 'p1', base / 'p2', base / 'p3'
    hold_cmd = subprocess.list2cmdline([sys.executable, str(helper), 'hold', str(mark), str(go)])
    rec2_cmd = subprocess.list2cmdline([sys.executable, str(helper), 'record', str(order_log), 'p2'])
    rec3_cmd = subprocess.list2cmdline([sys.executable, str(helper), 'record', str(order_log), 'p3'])
    common = "live_check_cmd = 'exit 0'\n[test_select]\nenforce = false\n"

    init_repo(p1, qenv, {'phase.toml': f"build_cmd = '{hold_cmd}'\ntest_cmd = 'exit 0'\n{common}"}, accept=True)
    init_repo(p2, qenv, {'phase.toml': f"build_cmd = 'exit 0'\ntest_cmd = '{rec2_cmd}'\n{common}"}, accept=True)
    init_repo(p3, qenv, {'phase.toml': f"build_cmd = 'exit 0'\ntest_cmd = '{rec3_cmd}'\n{common}"}, accept=True)

    handles = []
    try:
        h1 = start_bg([EXE, 'run', 'build'], p1, qenv, base / 'p1_run')
        handles.append(h1)
        wait_for(
            lambda: mark.exists() and any(h.get('project') == 'p1' for h in queue_compute(qenv, base).get('holders') or []),
            'p1 holds the compute lane',
        )

        # --alone guarantees p2 and p3 wait for p1 even on an idle PC, and never share a seat with each other.
        h2 = start_bg([EXE, 'run', 'test', '--alone', '--priority', '5'], p2, qenv, base / 'p2_run')
        handles.append(h2)
        wait_for(
            lambda: any(w.get('project') == 'p2' for w in queue_compute(qenv, base).get('waiting') or []),
            'p2 (priority 5) appears in phase queue --json',
        )

        h3 = start_bg([EXE, 'run', 'test', '--alone', '--priority', '0'], p3, qenv, base / 'p3_run')
        handles.append(h3)
        wait_for(
            lambda: {'p2', 'p3'} <= {w.get('project') for w in queue_compute(qenv, base).get('waiting') or []},
            'p3 (priority 0) and p2 (priority 5) wait in phase queue --json',
        )

        waiting = queue_compute(qenv, base).get('waiting') or []
        projects = [w.get('project') for w in waiting]
        priorities = [w.get('priority') for w in waiting]
        out.append(fmt('order', 'phase queue --json orders level 0 before level 5',
                       projects == ['p3', 'p2'] and priorities == [0, 5], (projects, priorities)))

        go.write_text('1', encoding='utf-8')
        c1 = wait_proc(h1[0], 'p1 build finishes after release')
        c3 = wait_proc(h3[0], 'p3 (priority 0) finishes')
        c2 = wait_proc(h2[0], 'p2 (priority 5) finishes')
    finally:
        go.write_text('1', encoding='utf-8')
        close_bg(handles)

    errs = [h[4].read_text(encoding='utf-8', errors='replace')[-400:] if h[4].exists() else '' for h in (h1, h2, h3)]
    out.append(fmt('order', 'all three runs pass', (c1, c2, c3) == (0, 0, 0), ((c1, c2, c3), errs)))
    started = [line.strip() for line in order_log.read_text(encoding='utf-8').splitlines() if line.strip()] if order_log.exists() else []
    out.append(fmt('order', 'level 0 (p3) starts before level 5 (p2)', started == ['p3', 'p2'], started))
    return out


def times():
    """A Python sample project runs twice; the second run reports expected_seconds in its JSON."""
    out = []
    root = LAB / 'times' / 'repo'
    qenv = queue_env(LAB / 'queue-times')
    init_repo(root, qenv, {
        '.gitignore': '__pycache__/\n.pytest_cache/\n',
        'pytest.ini': '[pytest]\n',
        'phase.toml': "live_check_cmd = 'exit 0'\n[test_select]\npython_runner = 'python -m pytest'\n",
        'test_a.py': 'import time\ndef test_a():\n    time.sleep(0.1)\n',
        'test_b.py': 'import time\ndef test_b():\n    time.sleep(0.1)\n',
        'test_c.py': 'import time\ndef test_c():\n    time.sleep(0.1)\n',
    })
    r1 = run_cmd([EXE, '--json', 'test-changed', '--all'], root, qenv, 'times first run')
    out.append(fmt('times', 'first run passes', r1.returncode == 0, r1.stdout[-1000:] + r1.stderr[-1000:]))
    r2 = run_cmd([EXE, '--json', 'test-changed', '--all'], root, qenv, 'times second run')
    data = json.loads(r2.stdout or '{}').get('data') or {}
    exp = data.get('expected_seconds')
    out.append(fmt('times', 'second run passes', r2.returncode == 0, r2.stdout[-1000:] + r2.stderr[-1000:]))
    out.append(fmt('times', 'second run has expected_seconds in JSON', isinstance(exp, (int, float)) and exp > 0, exp))
    return out


def hang():
    """A test takes 1 s first and 130 s next; phase warns, reports slow in queue --json, and still passes."""
    out = []
    base = LAB / 'hang'
    root = base / 'repo'
    qenv = queue_env(LAB / 'queue-hang')
    init_repo(root, qenv, {
        '.gitignore': '__pycache__/\n.pytest_cache/\n',
        'pytest.ini': '[pytest]\n',
        'phase.toml': "live_check_cmd = 'exit 0'\n[test_select]\npython_runner = 'python -m pytest'\n",
        'delay.txt': '1\n',
        'test_hang.py': "import pathlib, time\ndef test_hang():\n    time.sleep(float(pathlib.Path('delay.txt').read_text(encoding='utf-8').strip()))\n",
    })
    r1 = run_cmd([EXE, '--json', 'test-changed', '--all'], root, qenv, 'hang first run (1s)')
    out.append(fmt('hang', 'first run (1s) passes', r1.returncode == 0, r1.stdout[-1000:] + r1.stderr[-1000:]))

    (root / 'delay.txt').write_text('130\n', encoding='utf-8', newline='\n')
    handles = []
    saw_slow = []
    try:
        h = start_bg([EXE, '--json', 'test-changed', '--all'], root, qenv, base / 'hang_run')
        handles.append(h)
        proc, _, _, out_path, err_path = h
        deadline = time.time() + HANG_LIMIT
        while time.time() < deadline:
            holders = queue_compute(qenv, base).get('holders') or []
            found = [s for holder in holders for s in (holder.get('slow') or [])]
            if found:
                saw_slow = found
                break
            if proc.poll() is not None:
                break
            time.sleep(1.0)
        remaining = max(1.0, deadline - time.time())
        code = wait_proc(proc, 'hanging test run (130s) to finish', limit=remaining)
    finally:
        close_bg(handles)

    out_text = out_path.read_text(encoding='utf-8', errors='replace') if out_path.exists() else ''
    err_text = err_path.read_text(encoding='utf-8', errors='replace') if err_path.exists() else ''
    out.append(fmt('hang', 'slow appears in phase queue --json while running',
                   any(s.get('name') == 'python:test_hang.py' for s in saw_slow), saw_slow))
    out.append(fmt('hang', 'warning with test name is in the output',
                   'python:test_hang.py' in err_text and 'may hang' in err_text.lower(), err_text[-1200:]))
    out.append(fmt('hang', 'the hanging test run still passes', code == 0, out_text[-1000:] + err_text[-1000:]))
    return out


t0 = time.time()
bad = 0
with ThreadPoolExecutor(3) as pool:
    jobs = [(fn.__name__, pool.submit(fn)) for fn in (hang, order, times)]
    for name, fut in jobs:
        try:
            lines = fut.result()
        except BaseException as exc:
            lines = [f'FAIL {name} - {type(exc).__name__}: {exc}'[:2500]]
        for line in lines:
            bad += line.startswith('FAIL')
            print(line, flush=True)
print('BAD' if bad else 'ALL OK', bad, f'{time.time() - t0:.0f}s')
sys.exit(bad > 0)
