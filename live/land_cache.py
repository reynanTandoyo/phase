"""Land check cache survival, shared folder, and rejoined group checks with real cargo (GitHub #90).
land_cache.py <phase.exe> <new folder>"""
import json, os, pathlib, re, shutil, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

EXE, LAB = str(pathlib.Path(sys.argv[1]).resolve()), pathlib.Path(sys.argv[2]).resolve()
if LAB.exists():
    sys.exit('exists')

REAL_CARGO = shutil.which('cargo')
if not REAL_CARGO:
    sys.exit('cargo not found on PATH')

R, WT, LOG = LAB / 'ws', LAB / 'wt', LAB / 'checks'
SHARED = R / 'target' / 'phase-land-check'

env = {k: v for k, v in os.environ.items() if not k.startswith('PHASE_') and k != 'CARGO_TARGET_DIR'}
env['PATH'] = str(LAB / 'bin') + os.pathsep + os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
env['CARGO_TERM_COLOR'] = 'never'
env['PHASE_QUEUE_DIR'] = str(LAB / 'queue')
env['LIVE_REAL_CARGO'] = REAL_CARGO
env['LIVE_CHECK_LOG'] = str(LOG)

# Stand-in todo: `list` returns no open tasks so cycles can advance to DONE, while `show` lets dispatch run.
TODO = r'''fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let task = |id: &str| format!("{{\"id\":\"{id}\",\"title\":\"sample\",\"status\":\"open\",\"difficulty\":1}}");
    match a.first().map(String::as_str) {
        Some("brief") => println!("work"),
        Some("show") => println!("{{\"ok\":true,\"data\":{}}}", task(&a[1])),
        Some("list") => println!("{{\"ok\":true,\"data\":{{\"running_version\":\"99.0.0\",\"tasks\":[],\"count\":0}}}}"),
        _ if a.iter().any(|x| x == "--help") => println!("usage: todo done [--defer-verify]"),
        _ => println!("{{\"ok\":true,\"data\":{{\"running_version\":\"99.0.0\"}}}}"),
    }
}'''

# Thin passthrough to real cargo: records every `cargo check` call's concurrency and CARGO_TARGET_DIR,
# and optionally holds a `cargo check` call on LIVE_HOLD_MARK / LIVE_HOLD_GO (with a 60 s cap).
CARGO_WRAP = r'''use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, exit};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let real = env::var("LIVE_REAL_CARGO").expect("LIVE_REAL_CARGO");
    let is_check = args.first().map(String::as_str) == Some("check");
    let mut active_file: Option<PathBuf> = None;

    if is_check {
        if let Ok(dir) = env::var("LIVE_CHECK_LOG") {
            let active = PathBuf::from(&dir).join("active");
            let calls = PathBuf::from(&dir).join("calls");
            let _ = fs::create_dir_all(&active);
            let _ = fs::create_dir_all(&calls);
            let pid = std::process::id();
            let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            let af = active.join(format!("{pid}-{ns}"));
            let _ = fs::write(&af, "1");
            let count = fs::read_dir(&active).map(|d| d.count()).unwrap_or(1);
            let target = env::var("CARGO_TARGET_DIR").unwrap_or_default();
            let cwd = env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
            let _ = fs::write(calls.join(format!("{ns}-{pid}.txt")), format!("{count}\n{target}\n{cwd}\n"));
            active_file = Some(af);
        }
        if let (Ok(mark), Ok(go)) = (env::var("LIVE_HOLD_MARK"), env::var("LIVE_HOLD_GO")) {
            let _ = fs::write(&mark, "1");
            for _ in 0..600 {
                if PathBuf::from(&go).exists() { break; }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    let status = Command::new(&real).args(&args).status().expect("spawn cargo");
    if let Some(af) = active_file {
        let _ = fs::remove_file(af);
    }
    exit(status.code().unwrap_or(1));
}'''

AGAIN = 'Checking again together with the waiting tasks:'
WAIT_LIMIT = 60


class Wrong(Exception):
    pass


bad = 0


def check(good, what, value=''):
    global bad
    bad += not good
    print(f'ok   {what}' if good else f'FAIL {what}: {value}'.replace('\n', ' | '), flush=True)


def norm(p):
    s = str(p).removeprefix('\\\\?\\')
    return os.path.normcase(os.path.normpath(os.path.abspath(s))) if s else ''


def write(root, files):
    for rel, text in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding='utf-8', newline='\n')


def append(root, rel, text):
    p = root / rel
    write(root, {rel: (p.read_text(encoding='utf-8') if p.exists() else '') + text})


def sh(cmd, cwd=R, extra={}):
    return subprocess.run(
        [str(c) for c in cmd], cwd=cwd, env={**env, **extra},
        capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=WAIT_LIMIT,
    )


def must(cmd, cwd=R, extra={}):
    r = sh(cmd, cwd, extra)
    if r.returncode:
        raise Wrong(f'{cmd}: exit {r.returncode} {r.stdout[-800:]}{r.stderr[-800:]}')
    return r


def commit(root, what):
    must(['git', 'add', '-A'], root)
    must(['git', 'commit', '-qm', what], root)


def wait(done, what, limit=WAIT_LIMIT):
    end = time.time() + limit
    while not done() and time.time() < end:
        time.sleep(0.1)
    ok = done()
    check(ok, what, f'timed out after {limit}s waiting for: {what}')
    if not ok:
        raise Wrong(f'timed out after {limit}s waiting for: {what}')


def read_calls():
    calls_dir = LOG / 'calls'
    if not calls_dir.exists():
        return []
    out = []
    for p in sorted(calls_dir.iterdir()):
        lines = p.read_text(encoding='utf-8').splitlines()
        count = int(lines[0]) if lines else 0
        target = lines[1] if len(lines) > 1 else ''
        cwd = lines[2] if len(lines) > 2 else ''
        out.append((count, target, cwd))
    return out


def clear_calls():
    calls_dir = LOG / 'calls'
    if calls_dir.exists():
        for p in calls_dir.iterdir():
            p.unlink()


def manifest(name, rest=''):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{rest}'


def phase_toml(limit_line=''):
    return (
        'presets = ["rust"]\n'
        'test_cmd = "exit 0"\n'
        'build_cmd = "exit 0"\n'
        'live_check_cmd = "exit 0"\n'
        f'{limit_line}'
        '[test_select]\n'
        'enforce = false\n'
        '[runners.claude]\n'
        'launch = "exit 0"\n'
        '[runners.antigravity]\n'
        'launch = "exit 0"\n'
    )


def setup():
    exe = '.exe' if os.name == 'nt' else ''
    write(LAB, {'todo.rs': TODO, 'cargo_wrap.rs': CARGO_WRAP})
    (LAB / 'bin').mkdir()
    must(['rustc', '-o', LAB / 'bin' / f'todo{exe}', LAB / 'todo.rs'], LAB)
    must(['rustc', '-o', LAB / 'bin' / f'cargo{exe}', LAB / 'cargo_wrap.rs'], LAB)
    write(R, {
        '.gitignore': 'target/\n',
        'phase.toml': phase_toml(),
        'Cargo.toml': '[workspace]\nmembers = ["low","a","b","c","d","other"]\nresolver = "2"\n',
        'low/Cargo.toml': manifest('low'), 'low/src/lib.rs': 'pub fn val() -> u32 { 1 }\n',
        'a/Cargo.toml': manifest('a', '[dependencies]\nlow = { path = "../low" }\n'),
        'a/src/lib.rs': 'pub fn a() -> u32 { low::val() }\n',
        'b/Cargo.toml': manifest('b', '[dependencies]\nlow = { path = "../low" }\n'),
        'b/src/lib.rs': 'pub fn b() -> u32 { low::val() }\n',
        'c/Cargo.toml': manifest('c'), 'c/src/lib.rs': 'pub fn c() -> u32 { 2 }\n',
        'd/Cargo.toml': manifest('d'), 'd/src/lib.rs': 'pub fn d() -> u32 { 4 }\n',
        'other/Cargo.toml': manifest('other'), 'other/src/lib.rs': 'pub fn other() -> u32 { 3 }\n',
    })
    must(['cargo', 'generate-lockfile', '--offline'])
    for a in (['init', '-q', '-b', 'main'], ['config', 'user.email', 't@example.com'],
              ['config', 'user.name', 'T'], ['config', 'core.autocrlf', 'false']):
        must(['git', *a])
    must([EXE, 'hooks', 'install'])
    commit(R, 'start')
    must([EXE, 'config', 'accept', '--reason', 'live check'])


def worktree(task):
    path = WT / task.lower()
    must(['git', 'worktree', 'add', '-q', '-b', task.lower(), path, 'main'])
    must([EXE, 'dispatch', task])
    return path


def land(task, path, extra={}):
    r = sh([EXE, '--json', 'land', task], path, extra)
    check(r.returncode == 0, f'{task} lands', (r.returncode, r.stdout[-800:], r.stderr[-800:]))
    return r.stderr


def to_done():
    for cmd in (['advance'], ['run', 'test'], ['advance'], ['run', 'build'],
                ['advance'], ['run', 'live-check'], ['advance']):
        must([EXE, *cmd])


def finish_json():
    r = must([EXE, '--json', 'finish'])
    return json.loads(r.stdout).get('data') or {}


def cache_survives():
    """Cycle 1 lands and finishes keeping target/phase-land-check; Cycle 2 first landing checks only b."""
    must([EXE, 'start'])
    wt1 = worktree('T-001')
    append(wt1, 'a/src/lib.rs', 'pub fn a1() -> u32 { 1 }\n')
    commit(wt1, 'T-001')
    land('T-001', wt1)
    to_done()
    data = finish_json()
    cache = data.get('land_check_cache') or {}
    check(SHARED.is_dir() and cache.get('kept') is True and cache.get('removed') is False,
          'cycle 1 finish keeps target/phase-land-check', (SHARED.is_dir(), cache))

    must([EXE, 'start'])
    wt2 = worktree('T-002')
    append(wt2, 'b/src/lib.rs', 'pub fn b2() -> u32 { 2 }\n')
    commit(wt2, 'T-002')
    err = land('T-002', wt2)
    checked = re.findall(r'\bChecking\s+(\S+)\s+v', err)
    unchanged = set(checked) & {'low', 'a', 'c', 'd', 'other'}
    check(bool(checked) and set(checked) == {'b'} and not unchanged,
          'cycle 2 first landing checks only the changed crate b', (checked, err[-1200:]))
    must(['git', 'worktree', 'remove', '--force', wt2])


def own_folder():
    """Run cargo clippy in one worktree (creating its own target/), then land both at once."""
    wt3, wt4 = worktree('T-003'), worktree('T-004')
    append(wt3, 'a/src/lib.rs', 'pub fn a3() -> u32 { 3 }\n')
    commit(wt3, 'T-003')
    append(wt4, 'b/src/lib.rs', 'pub fn b4() -> u32 { 4 }\n')
    commit(wt4, 'T-004')
    must(['cargo', 'clippy', '--all-targets'], wt3)
    check((wt3 / 'target').is_dir(), 'worktree T-003 has its own target folder')

    clear_calls()
    with ThreadPoolExecutor(2) as pool:
        f3 = pool.submit(land, 'T-003', wt3)
        f4 = pool.submit(land, 'T-004', wt4)
        f3.result(timeout=WAIT_LIMIT)
        f4.result(timeout=WAIT_LIMIT)

    calls = read_calls()
    want_dir = norm(SHARED)
    all_shared = bool(calls) and all(norm(t) == want_dir for _, t, _ in calls)
    max_conc = max((c for c, _, _ in calls), default=0)
    check(all_shared, 'both landings use the shared land check folder', (want_dir, calls))
    check(max_conc == 1, 'never two cargo check processes of this project at once', calls)
    must(['git', 'worktree', 'remove', '--force', wt3])
    must(['git', 'worktree', 'remove', '--force', wt4])


def shared_rejoin():
    """Three tasks wait together; a hand commit in another crate lands during their check;
    they land after exactly one more shared check."""
    slow = worktree('T-005')
    three = ['T-006', 'T-007', 'T-008']
    wts = [worktree(t) for t in three]
    append(slow, 'd/src/lib.rs', 'pub fn d5() -> u32 { 5 }\n')
    commit(slow, 'T-005')
    for task, wt, rel in zip(three, wts, ('a/src/lib.rs', 'b/src/lib.rs', 'c/src/lib.rs')):
        append(wt, rel, f'pub fn of_{task.lower().replace("-", "_")}() -> u32 {{ 1 }}\n')
        commit(wt, task)

    slow_mark, slow_go = LAB / 'slow.mark', LAB / 'slow.go'
    three_mark, three_go = LAB / 'three.mark', LAB / 'three.go'
    ready = R / '.git' / 'phase' / 'run' / 'land-ready'
    clear_calls()

    with ThreadPoolExecutor(4) as pool:
        try:
            first = pool.submit(land, 'T-005', slow, {'LIVE_HOLD_MARK': str(slow_mark), 'LIVE_HOLD_GO': str(slow_go)})
            wait(slow_mark.exists, 'blocker check starts')
            jobs = [pool.submit(land, t, p, {'LIVE_HOLD_MARK': str(three_mark), 'LIVE_HOLD_GO': str(three_go)})
                    for t, p in zip(three, wts)]
            wait(lambda: all((ready / f'{t}.json').exists() for t in three), 'three tasks wait together')
            slow_go.write_text('1')
            wait(three_mark.exists, 'shared check of the three starts')
            first.result(timeout=WAIT_LIMIT)
            append(R, 'other/src/lib.rs', 'pub fn hand() -> u32 { 9 }\n')
            commit(R, 'hand commit in other')
        finally:
            slow_go.write_text('1')
            three_go.write_text('1')
        errs = [j.result(timeout=WAIT_LIMIT) for j in jobs]

    calls = read_calls()
    max_conc = max((c for c, _, _ in calls), default=0)
    # 1 check for T-005 + 2 shared checks for the three (initial + exactly one more).
    check(len(calls) == 3, 'three tasks land after exactly one more cargo check', calls)
    check(max_conc == 1, 'never two cargo check processes during shared rejoin', calls)
    check(all(e.count(AGAIN) == 1 and 'Repeating land check' not in e for e in errs),
          'all three rejoin together once instead of repeating one by one', [e[-600:] for e in errs])

    journal = [json.loads(l) for l in (R / '.git' / 'phase' / 'journal.jsonl').read_text(encoding='utf-8').splitlines()]
    lands = {e['details']['task']: e['details'] for e in journal if e.get('action') == 'land'}
    runs = sum((lands.get(t, {}).get('land_check') or {}).get('runs', 0) for t in three)
    statuses = [(lands.get(t, {}).get('land_check') or {}).get('status') for t in three]
    groups = [sorted(lands.get(t, {}).get('checked_with') or []) for t in three]
    check(runs == 2 and statuses == ['repeated'] * 3 and groups == [three] * 3,
          'journal records 2 shared runs and all three in checked_with', (runs, statuses, groups))


def over_limit():
    """A very small max_build_cache_gb removes target/phase-land-check in phase finish."""
    write(R, {'phase.toml': phase_toml('max_build_cache_gb = 0.000001\n')})
    commit(R, 'small cache limit')
    must([EXE, 'config', 'accept', '--reason', 'small cache limit'])
    to_done()
    data = finish_json()
    cache = data.get('land_check_cache') or {}
    check(not SHARED.exists() and cache.get('removed') is True and cache.get('reason') == 'over_limit',
          'over-limit finish removes target/phase-land-check', (SHARED.exists(), cache))


try:
    t0 = time.time()
    LAB.mkdir(parents=True)
    setup()
    for step in (cache_survives, own_folder, shared_rejoin, over_limit):
        step()
    print(f'elapsed {time.time() - t0:.1f}s', flush=True)
except Exception as e:
    check(False, 'the script ran to the end', repr(e))
print('BAD' if bad else 'ALL OK', bad)
sys.exit(bad > 0)
