"""One Rust build, doc tests and landings with real cargo (GitHub #74, #84, #85). rust_workspace.py <phase.exe> <new folder>"""
import json, os, pathlib, re, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_')) and k != 'CARGO_TARGET_DIR'}
env['PATH'] = str(LAB/'bin') + os.pathsep + os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
env['CARGO_TERM_COLOR'] = 'never'
R, WT = LAB/'ws', LAB/'wt'

# Every value that this script compares with what phase and cargo say.
LOW_BUILT = r'\bCompiling low v'                # test-changed builds low
BUILD_ENDS = r'Finished `test` profile.*\n'      # the last line of each cargo build
DOC_RUN = r'\s*Doc-tests '                      # what follows when cargo built for doc tests
LOW_NAMED = r'\b(?:Compiling|Checking) low v'   # the land check works on low
TOGETHER = r'Checking T-\d+.* together \('      # one line for each shared check
SHARED_KEY = 'checked_with'                     # in the details of a `land` journal entry
SKIPPED = 'skipped'                             # land_check.status of a land without a check

TASKS = [f'T-00{n}' for n in range(1, 10)]
FIRST, SECOND, SLOW, THREE, WEB, RENAMES, KEEPS = TASKS[0], TASKS[1], TASKS[2], TASKS[3:6], *TASKS[6:]
# The shared todo of the live check has no tasks; dispatch and land need some.
TODO = r'''fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let task = |id: &str| format!("{{\"id\":\"{id}\",\"title\":\"sample\",\"status\":\"open\",\"difficulty\":1}}");
    match a.first().map(String::as_str) {
        Some("brief") => println!("work"),
        Some("show") => println!("{{\"ok\":true,\"data\":{}}}", task(&a[1])),
        Some("list") => { let all: Vec<String> = (1..10).map(|n| task(&format!("T-00{n}"))).collect();
            println!("{{\"ok\":true,\"data\":{{\"running_version\":\"99.0.0\",\"tasks\":[{}],\"count\":9}}}}", all.join(",")); }
        _ if a.iter().any(|x| x == "--help") => println!("usage: todo done [--defer-verify]"),
        _ => println!("{{\"ok\":true,\"data\":{{\"running_version\":\"99.0.0\"}}}}"),
    }
}'''

class Wrong(Exception): pass

bad = 0
def check(good, what, value=''):
    global bad
    bad += not good
    print(f'ok   {what}' if good else f'FAIL {what}: {value}'.replace('\n', ' | '), flush=True)

def write(root, files):
    for rel, text in files.items():
        p = root/rel; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(text, encoding='utf-8', newline='\n')

def append(root, rel, text):
    p = root/rel
    write(root, {rel: (p.read_text(encoding='utf-8') if p.exists() else '') + text})

def sh(cmd, cwd=R, extra={}):
    return subprocess.run([str(c) for c in cmd], cwd=cwd, env={**env, **extra}, capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=240)

def must(cmd, cwd=R):
    r = sh(cmd, cwd)
    if r.returncode: raise Wrong(f'{cmd}: exit {r.returncode} {r.stdout[-800:]}{r.stderr[-800:]}')
    return r

def commit(root, what):
    must(['git','add','-A'], root); must(['git','commit','-qm',what], root)

def manifest(name, rest=''):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{rest}'

DOC = '/// ```\n/// assert!(true);\n/// ```\npub fn documented() {}\n#[test]\nfn works() {}\n'
# The folder of the package goes into the output of the build script; `.parent()` makes the land check read
# the script's own names, and `./web/x.js` names a file of this package.
BUILD = r'''use std::path::Path;
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let _up = Path::new(&dir).parent();
    let _script = "./web/x.js";
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("here.rs"), format!("pub const HERE: &str = include_str!(r\"{dir}/here.txt\");\n")).unwrap();
}
'''
# Holds the first check of the shared-check step until the three others wait.
SLOW_BUILD = r'''fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let (Ok(mark), Ok(go)) = (std::env::var("LIVE_MARK"), std::env::var("LIVE_GO")) else { return };
    std::fs::write(mark, "1").unwrap();
    for _ in 0..600 {
        if std::path::Path::new(&go).exists() { return }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
'''

def uses(name, feature):
    return manifest(name, f'[dependencies]\nlow = {{ path = "../low", features = ["{feature}"] }}\n')

def setup():
    write(LAB, {'todo.rs': TODO})
    (LAB/'bin').mkdir()
    must(['rustc','-o',LAB/'bin'/'todo.exe',LAB/'todo.rs'], LAB)
    write(R, {'.gitignore':'target/\n',
        'phase.toml':'presets = ["rust"]\ntest_cmd = "phase test-changed"\nlive_check_cmd = "exit 0"\n[runners.claude]\nlaunch = "exit 0"\n[runners.antigravity]\nlaunch = "exit 0"\n',
        'Cargo.toml':'[workspace]\nmembers = ["low","a","b","c","d"]\nresolver = "2"\n',
        'low/Cargo.toml': manifest('low', '[features]\nx = []\ny = []\n'), 'low/build.rs': BUILD, 'low/here.txt':'here\n', 'low/web/x.js':'// x\n',
        'low/src/lib.rs':'include!(concat!(env!("OUT_DIR"), "/here.rs"));\n' + DOC,
        'a/Cargo.toml': uses('a','x'), 'a/src/lib.rs':'pub fn here() -> &\'static str { low::HERE }\n' + DOC,
        'b/Cargo.toml': uses('b','y'), 'b/src/lib.rs':'pub fn here() -> &\'static str { low::HERE }\n' + DOC,
        'c/Cargo.toml': manifest('c'), 'c/src/main.rs':'fn main() {}\n#[test]\nfn works() {}\n', 'c/tests/it.rs':'#[test]\nfn works() {}\n',
        'd/Cargo.toml': manifest('d'), 'd/src/lib.rs':'pub fn d() {}\n#[test]\nfn works() {}\n',
        'web/text.txt':'text\n'})
    must(['cargo','generate-lockfile','--offline'])
    for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false']): must(['git',*a])
    must([EXE,'hooks','install'])
    commit(R, 'start')

def test_changed(*a):
    r = sh([EXE,'--json','test-changed',*a])
    try:
        d = json.loads(r.stdout)['data']
        selected = {u['id'].removeprefix('rust:') for u in d['selected']}
        same = {u.removeprefix('rust:') for u in d.get('same_program') or []}
        passed = {u['id'].removeprefix('rust:'): u['passed'] for u in d.get('results') or []}
    except Exception:
        raise Wrong(f'test-changed: exit {r.returncode} {r.stdout[-1500:]}{r.stderr[-800:]}')
    return r, selected, same, passed

def builds_of_low(err, for_docs=False):
    """How often cargo compiled low for test programs, or for doc tests: those have a cargo call of their own."""
    parts = re.split(BUILD_ENDS, err)
    return sum(len(re.findall(LOW_BUILT, part)) for part, after in zip(parts, parts[1:]) if bool(re.match(DOC_RUN, after)) == for_docs)

def packages(ids): return {i.split(':')[0] for i in ids}

# Their package runs a doc test or has a build script, so rustdoc could see anything: they run every time.
DOCS = {'low:doc', 'a:doc', 'b:doc'}

def selection():
    r, selected, _, passed = test_changed('--all')
    check(r.returncode == 0 and packages(passed) == {'low','a','b','c','d'} and 'd:doc' in passed and all(passed.values()), 'first run: every unit of the five packages passes', (r.returncode, passed, r.stderr[-800:]))
    built = builds_of_low(r.stderr)
    check(built == 1, 'first run: cargo compiles low once', built)
    built = builds_of_low(r.stderr, for_docs=True)
    runs = len(re.findall(BUILD_ENDS + DOC_RUN, r.stderr))
    check(runs == 1 and built <= 1, 'first run: one cargo call runs the doc tests and compiles low at most once', (runs, built))

    append(R, 'low/src/lib.rs', 'pub const CHANGED: u32 = 1;\n')
    r, selected, same, _ = test_changed()
    got = packages(selected | same)
    check(r.returncode == 0 and {'a','b'} <= got and 'c' not in got, 'a change in low selects a and b and not c', (r.returncode, sorted(selected | same)))
    for what, rel in (('changed', 'web/text.txt'), ('new', 'web/new.txt')):
        append(R, rel, 'more\n')
        r, selected, same, _ = test_changed()
        check(r.returncode == 0 and selected | same <= DOCS, f'a {what} file in web selects no test program and not the doc tests of d', (r.returncode, sorted(selected | same)))

    good = (R/'b/src/lib.rs').read_text(encoding='utf-8')
    append(R, 'b/src/lib.rs', 'pub fn broken() -> u32 { "no" }\n')
    r, selected, _, passed = test_changed('--all')
    of = lambda name: [v for i, v in passed.items() if i.split(':')[0] == name]
    check(r.returncode != 0 and of('b') and not any(of('b')), 'a broken b fails the units of b', (r.returncode, passed))
    check(of('a') and all(of('a')) and of('c') and all(of('c')), 'a broken b leaves a and c passed', passed)
    write(R, {'b/src/lib.rs': good})

def worktree(task):
    """A worker's worktree, recorded by `phase dispatch`; the launch starts nothing."""
    path = WT/task.lower()
    must(['git','worktree','add','-q','-b',task.lower(),path,'main'])
    must([EXE,'dispatch',task])
    return path

def land(task, path, extra={}):
    r = sh([EXE,'--json','land',task], path, extra)
    try: data = json.loads(r.stdout).get('data') or {}
    except Exception: data = {}
    status = (data.get('land_check') or {}).get('status')
    check(r.returncode == 0, f'{task} lands', (r.returncode, r.stdout[-800:], r.stderr[-800:]))
    return r.stderr, status

def names_low(task, err, want):
    found = bool(re.search(LOW_NAMED, err))
    check(found == want, f'{task}: cargo {"names" if want else "does not name"} low', err[-1200:])

def landings():
    commit(R, 'selection samples')
    must([EXE,'start'])
    first, second = worktree(FIRST), worktree(SECOND)
    append(first, 'low/src/lib.rs', 'pub const ADDED: u32 = 7;\n'); commit(first, FIRST)
    err, _ = land(FIRST, first)
    names_low(FIRST, err, True)
    must(['git','worktree','remove','--force',first])
    must(['git','rebase','-q','main'], second)
    append(second, 'b/src/lib.rs', 'pub fn added() -> u32 { low::ADDED }\n'); commit(second, SECOND)
    err, _ = land(SECOND, second)
    names_low(SECOND, err, False)

def shared():
    slow, three = worktree(SLOW), [worktree(t) for t in THREE]
    write(slow, {'c/build.rs': SLOW_BUILD}); commit(slow, SLOW)
    for task, path, rel in zip(THREE, three, ('a/src/lib.rs','b/src/lib.rs','c/src/main.rs')):
        append(path, rel, f'pub fn of_{path.name.replace("-", "_")}() {{}}\n'); commit(path, task)
    mark, go = LAB/'started', LAB/'go'
    ready = R/'.git'/'phase'/'run'/'land-ready'
    def wait(done, what):
        end = time.time() + 30
        while not done() and time.time() < end: time.sleep(0.1)
        check(done(), what, 'not within 30 seconds')
    with ThreadPoolExecutor(4) as pool:
        try:
            first = pool.submit(land, SLOW, slow, {'LIVE_MARK': str(mark), 'LIVE_GO': str(go)})
            wait(mark.exists, 'the first check runs')
            jobs = [pool.submit(land, t, p) for t, p in zip(THREE, three)]
            wait(lambda: all((ready/f'{t}.json').exists() for t in THREE), 'the three wait for the check')
        finally:
            go.write_text('1')
        names_low(SLOW, first.result()[0], False)
        errs = [j.result()[0] for j in jobs]
    for task, err in zip(THREE, errs): names_low(task, err, False)
    lines = [l for e in errs for l in e.splitlines() if re.search(TOGETHER, l)]
    check(len(lines) == 1, 'one shared check for the three', lines)
    journal = [json.loads(l) for l in (R/'.git'/'phase'/'journal.jsonl').read_text(encoding='utf-8').splitlines()]
    with_ = {e['details']['task']: sorted(e['details'].get(SHARED_KEY) or []) for e in journal if e.get('action') == 'land'}
    check(all(with_.get(t) == THREE for t in THREE), f'the journal shows {SHARED_KEY} with the three', with_)

def web():
    path = worktree(WEB)
    write(path, {'web/build.mjs':'// build\n'}); commit(path, WEB)
    err, status = land(WEB, path)
    check(status == SKIPPED, 'a change of web/build.mjs lands without a check', (status, err[-800:]))

def refused(task, path, reason):
    r = sh([EXE,'land',task], path)
    check(r.returncode == 1 and reason in r.stdout + r.stderr, f'{task} is refused: {reason}', (r.returncode, r.stdout[-800:], r.stderr[-800:]))

def own_code():
    """A check never sees the low of another task, although the files of the second task are older than the
    check of the first (GitHub #85)."""
    renames, keeps = worktree(RENAMES), worktree(KEEPS)
    low, b = 'low/src/lib.rs', 'b/src/lib.rs'
    write(renames, {low: (renames/low).read_text(encoding='utf-8').replace('fn documented', 'fn renamed')})
    # The wrong type keeps the task from landing; cargo has compiled its low by then.
    append(renames, b, 'pub fn wrong() -> u32 { low::renamed(); "no" }\n'); commit(renames, RENAMES)
    good = (keeps/b).read_text(encoding='utf-8')
    write(keeps, {b: good + 'pub fn calls() { low::renamed() }\n'}); commit(keeps, KEEPS)
    refused(RENAMES, renames, 'mismatched types')
    refused(KEEPS, keeps, 'cannot find function `renamed`')
    refused(RENAMES, renames, 'mismatched types')
    write(keeps, {b: good + 'pub fn calls() { low::documented() }\n'}); commit(keeps, KEEPS)
    land(KEEPS, keeps)

try:
    LAB.mkdir(parents=True)
    setup()
    for step in (selection, landings, shared, web, own_code): step()
except Exception as e:
    check(False, 'the script ran to the end', repr(e))
print('BAD' if bad else 'ALL OK', bad); sys.exit(bad > 0)
