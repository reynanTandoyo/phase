"""Creates the sample projects of same_tests.py. same_projects.py <new folder>"""
import os, pathlib, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
LAB = pathlib.Path(sys.argv[1]).resolve()

def write(root, files):
    for rel, text in files.items():
        p = root / rel; p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding='utf-8', newline='\n')

def git(root):
    for a in (['init','-q','-b','main'],['config','user.email','t@example.com'],['config','user.name','T'],['config','core.autocrlf','false'],['add','-A'],['commit','-qm','start']):
        subprocess.run(['git',*a],cwd=root,check=True,capture_output=True)

def ran(root): return (LAB/f'{root.name}.ran').as_posix()

def rust(name='rust', doc='/// demo::note("doc");\n'):
    r = LAB/name; log = ran(r)
    note = 'pub fn note(n: &str) { use std::io::Write; let mut f = std::fs::OpenOptions::new().create(true).append(true).open("%s").unwrap(); f.write_all(format!("{n}\\n").as_bytes()).unwrap(); }\n' % log
    t = lambda name, tag: f'#[test]\nfn {name}() {{ demo::note("{tag}"); }}\n'
    c = lambda name, tag: f'#[test]\nfn {name}() {{ crate::note("{tag}"); }}\n'
    decl = 'macro_rules! declare { ($n:ident) => { mod $n; }; }\ndeclare!(%s);\n'
    write(r, {
     '.gitignore':'target/\n','phase.toml':'live_check_cmd = "exit 0"\n',
     'Cargo.toml':'''[package]
name = "demo"
version = "0.1.0"
edition = "2021"
autobins = false

[features]
default = ["on"]
on = []
off = []
byself = ["chain"]
chain = []

[dev-dependencies]
demo = { path = ".", features = ["byself"] }

[[test]]
name = "selfon"
required-features = ["chain"]

[[bin]]
name = "tool"
path = "src/tool/main.rs"

[[bin]]
name = "plain"
path = "src/plain.rs"

[[bin]]
name = "gated_on"
path = "src/gated_on.rs"
required-features = ["on"]

[[bin]]
name = "gated_off"
path = "src/gated_off.rs"
required-features = ["off"]

[[example]]
name = "checked"
test = true

[[bench]]
name = "perf"
test = true
''',
     'src/lib.rs': note + decl % 'report' + 'pub mod plainmod;\n' + (f'/// ```\n{doc}/// ```\n' if doc else '') + 'pub fn documented() {}\n' + c('top','lib top') + '#[cfg(test)]\nmod tests {\n' + c('normal','lib tests::normal') + '#[cfg(test)]\nmod nested {\n' + c('deep','lib tests::nested::deep') + '}\n}\n',
     'src/report.rs': '#[cfg(test)]\nmod tests {\n' + c('hidden','lib report::tests::hidden') + '}\n',
     'src/plainmod.rs': c('no_cfg','lib plainmod::no_cfg'),
     'src/tool/main.rs': decl % 'checks' + 'fn main() {}\n',
     'src/tool/checks.rs': '#[cfg(test)]\nmod tests {\n' + t('in_bin','bin tool') + '}\n',
     'src/plain.rs':'fn main() {}\n',
     'src/gated_on.rs':'fn main() {}\n'+t('g','bin gated_on'),
     'src/gated_off.rs':'fn main() {}\n'+t('g','bin gated_off'),
     'examples/checked.rs':'fn main() {}\n'+t('e','example checked'),
     'examples/unchecked.rs':'fn main() {}\n'+t('e','example unchecked'),
     'benches/perf.rs':t('b','bench perf'),
     'benches/other.rs':t('b','bench other'),
     'tests/it.rs':t('i','test it'),
     'tests/selfon.rs':t('s','test selfon'),
    })
    subprocess.run(['cargo','generate-lockfile','--offline'],cwd=r,check=True,capture_output=True)
    git(r)

def ws():
    r = LAB/'ws'; log = ran(r)
    note = 'pub fn note(n: &str) { use std::io::Write; let mut f = std::fs::OpenOptions::new().create(true).append(true).open("%s").unwrap(); f.write_all(format!("{n}\\n").as_bytes()).unwrap(); }\n' % log
    t = lambda name, tag, cfg='': f'{cfg}#[test]\nfn {name}() {{ wscore::note("{tag}"); }}\n'
    on = '#[cfg(feature = "parallel")]\n'
    off = '#[cfg(not(feature = "parallel"))]\n'
    package = '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n'
    write(r, {
     '.gitignore':'target/\n','phase.toml':'live_check_cmd = "exit 0"\n',
     'Cargo.toml':'[workspace]\nmembers = ["core", "app"]\nresolver = "2"\n',
     # The package is not named core: that would hide the core crate of Rust.
     'core/Cargo.toml':package % 'wscore' + '\n[features]\nparallel = []\n',
     'core/src/lib.rs': note + '#[cfg(test)]\nmod tests {\n' + on + '#[test]\nfn gated() { crate::note("core lib gated"); }\n}\n',
     'core/tests/it.rs': t('on','core it on',on) + t('off','core it off',off) + t('plain','core it plain'),
     'app/Cargo.toml':package % 'app' + '\n[dependencies]\nwscore = { path = "../core", features = ["parallel"] }\n',
     'app/src/lib.rs': '#[cfg(test)]\nmod tests {\n' + t('app','app lib') + '}\n',
    })
    subprocess.run(['cargo','generate-lockfile','--offline'],cwd=r,check=True,capture_output=True)
    git(r)

def js(name, pkg, config, test_head):
    r = LAB/name; log = ran(r)
    body = lambda tag: test_head + f'import {{ appendFileSync }} from "node:fs";\ntest("t", () => {{ appendFileSync("{log}", "{tag}\\n"); }});\n'
    files = {'.gitignore':'node_modules/\n','phase.toml':'live_check_cmd = "exit 0"\n',
     'src/a.js':'export const a = 1;\n',
     'src/a.test.js':'import { a } from "./a.js";\n'+body('src/a.test.js'),
     'checks/b.check.js':'import { a } from "../src/a.js";\n'+body('checks/b.check.js'),
     'checks/deep/c.check.js':body('checks/deep/c.check.js'), **config}
    write(r, files)
    subprocess.run(['npm','install','--no-audit','--no-fund','--silent','-D',*pkg],cwd=r,check=True,shell=True)
    git(r)

VIT = 'import { test } from "vitest";\n'
def vit(name, ver):
    log = (LAB/f'{name}.ran').as_posix()
    js(name,[f'vitest@{ver}'],{
     'package.json':'{"name":"%s","private":true,"type":"module"}\n'%name,
     'vitest.config.js':'import { defineConfig } from "vitest/config";\nexport default defineConfig({ test: { include: ["src/**/*.test.js", "checks/**/*.check.js"], includeSource: ["src/**/*.js"] } });\n',
     'src/insource.js':'export const x = 1;\nif (import.meta.vitest) {\n  const { test } = import.meta.vitest;\n  const { appendFileSync } = await import("node:fs");\n  test("in", () => { appendFileSync("%s", "src/insource.js\\n"); });\n}\n'%log}, VIT)

def jest():
    js('jest',['jest@30','@babel/preset-env'],{
     'package.json':'{"name":"jest-lab","private":true,"jest":{"testMatch":["**/src/**/*.test.js","**/checks/**/*.check.js"]}}\n',
     'babel.config.json':'{"presets":[["@babel/preset-env",{"targets":{"node":"current"}}]]}\n'},'')

def py():
    r = LAB/'py'; log = ran(r)
    note = 'def note(n):\n    with open(r"%s", "a") as f:\n        f.write(n + "\\n")\n' % log
    doc = lambda tag: f'def f():\n    """\n    >>> from noter import note\n    >>> note("{tag}")\n    """\n'
    write(r,{'.gitignore':'__pycache__/\n.pytest_cache/\n','phase.toml':'live_check_cmd = "exit 0"\n',
     'pytest.ini':'[pytest]\naddopts = --doctest-modules --doctest-glob=*.txt\npython_files = test_*.py *_spec.py\npythonpath = .\n',
     'noter.py':note,'m.py':doc('m.py'),'pkg/__init__.py':'','pkg/n.py':doc('pkg/n.py'),'plain.py':'X = 1\n',
     'guide.txt':'>>> from noter import note\n>>> note("guide.txt")\n',
     'test_a.py':'from noter import note\ndef test_a():\n    note("test_a.py")\n',
     'b_spec.py':'from noter import note\ndef test_b():\n    note("b_spec.py")\n'})
    git(r)

if LAB.exists(): sys.exit(f'{LAB} exists already')
with ThreadPoolExecutor(5) as ex:
    for f in [ex.submit(rust),ex.submit(rust,'rust0',''),ex.submit(ws),ex.submit(vit,'vitest4','4.1.12'),ex.submit(vit,'vitest5','5'),ex.submit(jest),ex.submit(py)]: f.result()
print('created', *sorted(p.name for p in LAB.iterdir()))
