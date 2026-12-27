"""Every input that only the Rust build sees: does a change select the tests? rust_inputs.py <phase.exe> <new folder>"""
import json, os, pathlib, subprocess, sys
EXE, LAB = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
if LAB.exists(): sys.exit('exists')
env = {k:v for k,v in os.environ.items() if (k == 'PHASE_QUEUE_TOKEN' or not k.startswith('PHASE_'))}
env['PATH'] = os.environ['LIVE_TOOLS'] + os.pathsep + env['PATH']
R = LAB/'ws'
files = {'.gitignore':'target/\n','phase.toml':'live_check_cmd = "exit 0"\n','Cargo.toml':'[workspace]\nmembers = ["app","gen","other"]\nexclude = ["help"]\nresolver = "2"\n[workspace.package]\ndescription = "one"\n',
 'app/Cargo.toml':'[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n[lib]\ndoctest = false\n[dependencies]\ngen = { path = "../gen" }\n[build-dependencies]\nhelp = { path = "../help" }\n',
 'app/build.rs':'fn main() { println!("cargo::rerun-if-changed=data"); println!("cargo::rerun-if-changed=later.txt"); help::help(); println!("cargo::rustc-env=N={}", std::fs::read_dir("data").unwrap().count()); }\n','app/data/a.txt':'1\n','app/data/sub/b.txt':'1\n',
 'app/src/lib.rs':'pub const T: &str = include_str!("text.txt");\n#[test]\nfn u() { assert!(!T.is_empty() && gen::G > 0 && !env!("N").is_empty()); }\n','app/src/text.txt':'x\n',
 'app/tests/it.rs':'#[test]\nfn i() { assert!(app::T.len() > 0); }\n',
 'gen/Cargo.toml':'[package]\nname = "gen"\nversion = "0.1.0"\nedition = "2021"\nbuild = "make.rs"\n[lib]\ndoctest = false\n','gen/make.rs':'fn main() { let o = std::env::var("OUT_DIR").unwrap(); std::fs::write(format!("{o}/g.rs"), format!("pub const G: usize = {};", std::fs::read("number.txt").unwrap().len())).unwrap(); }\n','gen/number.txt':'12\n','gen/src/lib.rs':'include!(concat!(env!("OUT_DIR"), "/g.rs"));\n#[test]\nfn g() { assert!(G > 0); }\n',
 'help/Cargo.toml':'[package]\nname = "help"\nversion = "0.1.0"\nedition = "2021"\n','help/src/lib.rs':'pub fn help() {}\n',
 'other/Cargo.toml':'[package]\nname = "other"\nversion = "0.1.0"\nedition = "2021"\n[lib]\ndoctest = false\n','other/src/lib.rs':'#[test]\nfn o() {}\n',
 '.cargo/config.toml':'[build]\nrustflags = []\n'}
for f,t in files.items(): p = R/f; p.parent.mkdir(parents=True, exist_ok=True); p.write_text(t, newline='\n')
def sh(c): return subprocess.run(c, cwd=R, env=env, capture_output=True, text=True, encoding='utf-8')
r = sh(['cargo','generate-lockfile','--offline']); assert r.returncode == 0, r.stderr
for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','s']): sh(['git',*a])
def run(*a):
    r = sh([EXE,'--json','test-changed',*a]); d = json.loads(r.stdout); return r.returncode, {u['id'].replace('rust:',''): u.get('reason') for u in (d.get('data') or {}).get('selected') or []}, d
c,s,d = run('--all'); print('all', c, sorted(s)); c,s,d = run(); print('second', c, s); bad = 0
A = {'app:lib','app:test:it'}; G = A | {'gen:lib'}; ALL = G | {'other:lib'}
# What has to run, because the built program changes. Any other unit that got the change may be skipped after the build with the same program (T-403).
RUNS = {'app/src/text.txt':A,'app/data/new.txt':A,'gen/number.txt':{'gen:lib'},'.cargo/config.toml':ALL}
def got(s, d): return set(s) | {u.replace('rust:','') for u in (d.get('data') or {}).get('same_program') or []}
steps = [('app/src/text.txt','y\n',A),('app/data/a.txt','2\n',A),('app/data/sub/b.txt','2\n',A),('app/data/new.txt','2\n',A),('app/later.txt','2\n',A),('app/build.rs','// c\n',A),('help/src/lib.rs','// c\n',A),('gen/number.txt','3\n',G),('gen/make.rs','// c\n',G),('gen/README.md','c\n',G),('.cargo/config.toml','[env]\nFOO = "1"\n',ALL),('Cargo.toml','# c\n',ALL),('other/src/lib.rs','// c\n',{'other:lib'})]
for f,t,want in steps:
    p = R/f; p.write_text((p.read_text() if p.exists() else '') + t, newline='\n'); c,s,d = run(); miss, extra = (want - got(s, d)) | (RUNS.get(f, set()) - set(s)), got(s, d) - want
    bad += bool(miss) or c != 0; print('MISS' if miss else 'ok  ', f, 'exit', c, 'missing', sorted(miss), 'extra', sorted(extra), 'ran', sorted(s), '|', next(iter(s.values()), ''))
(R/'app/data/new.txt').unlink(); c,s,d = run(); bad += not A <= set(s); print('ok  ' if A <= set(s) else 'MISS', 'removed app/data/new.txt', sorted(s))
c,s,d = run(); bad += bool(s); print('ok  ' if not s else 'FAIL', 'then nothing', s); c,s,d = run('--audit'); print('audit', c, (d.get('data') or {}).get('missed')); bad += c != 0; print('BAD' if bad else 'ALL OK', bad); sys.exit(bad > 0)
