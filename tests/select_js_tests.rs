//! Tests for the JS/TS import graph of `phase test-changed` (T-183): test
//! discovery, the parser, specifier resolution (relative, index and
//! extensions, `.js` -> `.ts`, tsconfig `paths` with `extends`, `#imports`,
//! workspace packages), mocks, `import.meta.glob`, the Global fallbacks and
//! the global files, with temporary projects on disk. Also the test files that
//! only the project's runner names (T-354): which projects are asked, when the
//! answer is out of date, and the units it gives.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use phase::git::Repo;
use phase::select::engine::Reason;
use phase::select::js::{JsGraph, NODE_UNAVAILABLE, is_test_file, parse_source};
use phase::select::store::{PassStore, TestList, listed_files};
use phase::select::{Deps, FileUniverse, Project, Stack, StackGraph, jsonc, select};

const NODE: &str = "node v22.11.0";

/// A fake but content-dependent blob id.
fn blob(content: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in content.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Writes `files` into a new temporary directory and returns it with the
/// matching universe.
fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, FileUniverse) {
    let dir = tempfile::tempdir().unwrap();
    for (path, content) in files {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, content).unwrap();
    }
    let universe = FileUniverse::from_entries(
        files
            .iter()
            .map(|(path, content)| ((*path).to_string(), blob(content))),
    );
    (dir, universe)
}

fn discover(files: &[(&str, &str)]) -> Vec<Project> {
    let (dir, universe) = repo(files);
    JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap()
}

fn unit_deps<'a>(projects: &'a [Project], test: &str) -> &'a Deps {
    let id = format!("js:{test}");
    projects
        .iter()
        .flat_map(|project| project.units.iter())
        .find(|unit| unit.id == id)
        .map(|unit| &unit.deps)
        .unwrap_or_else(|| panic!("no unit {id}"))
}

fn deps(projects: &[Project], test: &str) -> BTreeSet<String> {
    match unit_deps(projects, test) {
        Deps::Files(files) => files.clone(),
        Deps::Global => panic!("{test} is Global, expected exact files"),
    }
}

fn is_global(projects: &[Project], test: &str) -> bool {
    matches!(unit_deps(projects, test), Deps::Global)
}

fn project<'a>(projects: &'a [Project], dir: &str) -> &'a Project {
    projects
        .iter()
        .find(|project| project.dir == dir)
        .unwrap_or_else(|| panic!("no project {dir:?}"))
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

const PKG: &str = r#"{ "name": "demo", "devDependencies": { "vitest": "^2.0.0" } }"#;

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn test_files_are_named_test_or_spec_or_live_in_tests_dirs() {
    for path in [
        "a.test.ts",
        "src/a.spec.tsx",
        "src/a.test.js",
        "src/a.test.mjs",
        "src/a.spec.cts",
        "src/a.e2e.test.mts",
        "src/__tests__/helper.ts",
        "src/__tests__/deep/b.jsx",
        "A.TEST.TS",
    ] {
        assert!(is_test_file(path), "{path} should be a test file");
    }
    for path in [
        "src/a.ts",
        "src/test.ts",
        "src/a.test.d.ts",
        "src/a.test.json",
        "src/a.test.css",
        "node_modules/x/a.test.js",
        "pkg/node_modules/x/__tests__/a.js",
        "src/__tests__/data.json",
        "src/__tests__.ts",
        ".test.ts",
    ] {
        assert!(!is_test_file(path), "{path} should not be a test file");
    }
}

#[test]
fn projects_units_ids_and_run_specs() {
    let projects = discover(&[
        ("package.json", PKG),
        ("src/a.ts", "export const a = 1;"),
        ("src/a.test.ts", "import { a } from './a';"),
        ("my tests/b.spec.js", "require('../src/a');"),
        ("packages/web/package.json", r#"{ "name": "web" }"#),
        ("packages/web/src/c.test.tsx", "export {};"),
        ("packages/web/src/__tests__/d.ts", "export {};"),
        ("packages/empty/package.json", r#"{ "name": "empty" }"#),
        ("packages/empty/index.js", "module.exports = 1;"),
        ("node_modules/lib/package.json", r#"{ "name": "lib" }"#),
        ("node_modules/lib/x.test.js", "export {};"),
        ("loose/e.test.ts", "export {};"),
    ]);
    let dirs: Vec<&str> = projects.iter().map(|p| p.dir.as_str()).collect();
    // A project without tests is left out; `loose/` belongs to the root.
    assert_eq!(dirs, vec!["", "packages/web"]);
    let root = project(&projects, "");
    assert_eq!(root.stack, Stack::Js);
    assert_eq!(root.toolchain, NODE);
    let ids: Vec<&str> = root.units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "js:loose/e.test.ts",
            "js:my%20tests/b.spec.js",
            "js:src/a.test.ts"
        ]
    );
    assert_eq!(root.units[1].run.target, "my tests/b.spec.js");
    let web = project(&projects, "packages/web");
    assert_eq!(web.units[0].id, "js:packages/web/src/__tests__/d.ts");
    let unit = &web.units[1];
    assert_eq!(unit.id, "js:packages/web/src/c.test.tsx");
    assert_eq!(unit.stack, Stack::Js);
    assert_eq!(unit.project_dir, "packages/web");
    assert_eq!(unit.run.kind, "file");
    assert_eq!(unit.run.target, "src/c.test.tsx");
    assert!(unit.run.package.is_empty());
}

#[test]
fn a_repository_without_package_json_has_no_projects() {
    let projects = discover(&[("src/a.test.ts", "export {};")]);
    assert!(projects.is_empty());
}

#[test]
fn toolchain_line_names_node() {
    assert!(NODE_UNAVAILABLE.starts_with("node"));
    let line = phase::select::js::node_version(std::path::Path::new("."));
    assert!(line.starts_with("node"), "{line}");
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

#[test]
fn parser_finds_every_import_form() {
    let source = r#"
import def from './a';
import { b1, b2 as bb } from "./b";
import * as c from './c';
import './d';
import type { E } from './e';
export { f } from './f';
export * from './g';
export * as h from './h';
const i = require('./i');
const j = await import('./j');
import k = require('./k');
const l = require.resolve('./l');
const m = import.meta.resolve('./m');
vi.mock('./n', () => ({}));
jest.mock('./o');
vi.doMock('./p');
const q = await vi.importActual('./q');
const r = jest.requireActual('./r');
const s = new URL('./s.wasm', import.meta.url);
const t = new URL('t.png', import.meta.url);
const u = import(`./u`);
import v from './v' with { type: 'json' };
const files = import.meta.glob('./pages/*.ts');
const more = import.meta.glob(['./a/*.ts', '!./a/skip.ts'], { eager: true });
/// <reference path="./types.d.ts" />
"#;
    let parsed = parse_source(source);
    assert!(!parsed.dynamic);
    let expected: Vec<String> = [
        "./a", "./b", "./c", "./d", "./e", "./f", "./g", "./h", "./i", "./j", "./k", "./l", "./m",
        "./n", "./o", "./p", "./q", "./r", "./s.wasm", "./t.png", "./u", "./v",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    assert_eq!(parsed.specifiers, expected);
    assert_eq!(
        parsed.globs,
        vec!["./pages/*.ts", "./a/*.ts", "!./a/skip.ts"]
    );
    assert_eq!(parsed.references, vec!["./types.d.ts"]);
}

#[test]
fn parser_skips_comments_strings_templates_and_regexes() {
    let source = r#"
// import x from './comment';
/* require('./block') */
const s = "require('./string')";
const t = 'import("./single")';
const tpl = `import a from './template'`;
const re = /require\('.\/regex'\)/g;
const re2 = /['"]/;
const half = 10 / 2; import real from './real';
const jsx = <p>Don't stop</p>;
const after = require('./after-jsx');
const close = <div>{x}</div>; import './closing';
const nested = `${require('./in-template')} text ${`${import('./deeper')}`}`;
const obj = { from: 'x', require: true };
"#;
    let parsed = parse_source(source);
    assert_eq!(
        parsed.specifiers,
        vec![
            "./real",
            "./after-jsx",
            "./closing",
            "./in-template",
            "./deeper"
        ]
    );
    assert!(!parsed.dynamic, "{parsed:?}");
}

#[test]
fn parser_flags_non_literal_imports() {
    for source in [
        "const m = require(name);",
        "const m = require('./a' + name);",
        "const m = await import(path);",
        "const m = await import(`./locale/${lang}.js`);",
        "vi.mock(name);",
        "jest.mock(`./${name}`);",
        "const files = import.meta.glob(patterns);",
        "const load = require; load('./x');",
        "const ctx = require.context('./dir', true);",
        "const r = createRequire(import.meta.url); r('./x');",
        "define(['require'], function (require) { return require; });",
    ] {
        assert!(parse_source(source).dynamic, "{source} should be dynamic");
    }
    for source in [
        "if (typeof require === 'function') {}",
        "declare function require(id: string): any;",
        "import { createRequire } from 'node:module';",
        "const require = createRequire(import.meta.url); require('./x');",
        "if (require.main === module) {}",
        "const m = vi.mocked(fn);",
        "vi.mock(import('./x'), () => ({}));",
    ] {
        assert!(!parse_source(source).dynamic, "{source} should be literal");
    }
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

#[test]
fn every_import_form_is_followed_through_the_graph() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "src/all.test.ts",
            r#"
import a from './a';
import './b';
export * from './c';
const d = require('./d');
const e = await import('./e');
import type { F } from './f';
// import never from './never';
const s = "require('./never')";
"#,
        ),
        ("src/a.ts", "import { x } from './x';"),
        ("src/x.ts", "export const x = 1;"),
        ("src/b.ts", ""),
        ("src/c.ts", ""),
        ("src/d.js", ""),
        ("src/e.mjs", ""),
        ("src/f.ts", ""),
        ("src/never.ts", ""),
        ("src/unused.ts", ""),
    ]);
    assert_eq!(
        deps(&projects, "src/all.test.ts"),
        set(&[
            "package.json",
            "src/a.ts",
            "src/all.test.ts",
            "src/b.ts",
            "src/c.ts",
            "src/d.js",
            "src/e.mjs",
            "src/f.ts",
            "src/x.ts",
        ])
    );
}

#[test]
fn index_and_extension_resolution() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "src/r.test.tsx",
            r#"
import lib from './lib';
import Button from './Button';
import data from './data.json';
import './styles.css';
import logo from './logo.svg?react';
import cfg from '../config';
"#,
        ),
        ("src/lib/index.ts", "export * from './inner';"),
        ("src/lib/inner.ts", ""),
        ("src/Button.tsx", ""),
        ("src/data.json", "{}"),
        ("src/styles.css", ""),
        ("src/logo.svg", ""),
        ("config/index.js", ""),
    ]);
    assert_eq!(
        deps(&projects, "src/r.test.tsx"),
        set(&[
            "config/index.js",
            "package.json",
            "src/Button.tsx",
            "src/data.json",
            "src/lib/index.ts",
            "src/lib/inner.ts",
            "src/logo.svg",
            "src/r.test.tsx",
            "src/styles.css",
        ])
    );
}

#[test]
fn js_specifier_reaches_the_ts_file() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "src/m.test.ts",
            "import { a } from './a.js';\nimport { b } from './b.mjs';\nimport C from './C.jsx';",
        ),
        ("src/a.ts", ""),
        ("src/b.mts", ""),
        ("src/C.tsx", ""),
    ]);
    assert_eq!(
        deps(&projects, "src/m.test.ts"),
        set(&[
            "package.json",
            "src/C.tsx",
            "src/a.ts",
            "src/b.mts",
            "src/m.test.ts"
        ])
    );
}

#[test]
fn unresolved_relative_import_makes_the_unit_global() {
    let projects = discover(&[
        ("package.json", PKG),
        ("src/a.test.ts", "import gen from './generated/api';"),
        ("src/b.test.ts", "import x from '../../outside';"),
        ("src/c.test.ts", "import ok from './ok';"),
        ("src/ok.ts", ""),
    ]);
    assert!(is_global(&projects, "src/a.test.ts"));
    assert!(is_global(&projects, "src/b.test.ts"));
    assert!(!is_global(&projects, "src/c.test.ts"));
}

#[test]
fn tsconfig_paths_and_base_url_with_extends() {
    let projects = discover(&[
        (
            "tsconfig.base.json",
            r#"{
  // shared options
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@app/*": ["app/src/*"],
      "@shared": ["shared/index.ts"], /* trailing comma follows */
    },
  },
}"#,
        ),
        ("app/package.json", r#"{ "name": "app" }"#),
        (
            "app/tsconfig.json",
            r#"{ "extends": "../tsconfig.base.json", "include": ["src"] }"#,
        ),
        (
            "app/src/p.test.ts",
            "import { f } from '@app/feature';\nimport s from '@shared';\nimport u from 'app/src/util';",
        ),
        ("app/src/feature.ts", ""),
        ("app/src/util.ts", ""),
        ("shared/index.ts", ""),
    ]);
    assert_eq!(
        deps(&projects, "app/src/p.test.ts"),
        set(&[
            "app/package.json",
            "app/src/feature.ts",
            "app/src/p.test.ts",
            "app/src/util.ts",
            "app/tsconfig.json",
            "shared/index.ts",
            "tsconfig.base.json",
        ])
    );
    let app = project(&projects, "app");
    assert!(app.global_files.contains("app/tsconfig.json"));
    assert!(app.global_files.contains("tsconfig.base.json"));
}

#[test]
fn tsconfig_paths_without_base_url_are_relative_to_the_config() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "paths": { "~/*": ["./src/*"] } } }"#,
        ),
        ("src/t.test.ts", "import x from '~/lib/x';"),
        ("src/lib/x.ts", ""),
    ]);
    assert!(deps(&projects, "src/t.test.ts").contains("src/lib/x.ts"));
}

#[test]
fn package_json_imports_resolve_hash_aliases() {
    let projects = discover(&[
        (
            "package.json",
            r##"{
  "name": "demo",
  "imports": {
    "#utils/*": "./src/utils/*.js",
    "#db": { "node": "./src/db/node.ts", "default": "./src/db/browser.ts" }
  }
}"##,
        ),
        (
            "src/h.test.ts",
            "import { add } from '#utils/math';\nimport db from '#db';",
        ),
        ("src/utils/math.ts", ""),
        ("src/db/node.ts", ""),
        ("src/db/browser.ts", ""),
        ("src/u.test.ts", "import x from '#missing';"),
    ]);
    assert_eq!(
        deps(&projects, "src/h.test.ts"),
        set(&[
            "package.json",
            "src/db/browser.ts",
            "src/db/node.ts",
            "src/h.test.ts",
            "src/utils/math.ts",
        ])
    );
    assert!(is_global(&projects, "src/u.test.ts"));
}

#[test]
fn pnpm_workspace_package_resolves_to_its_files() {
    let projects = discover(&[
        ("package.json", r#"{ "name": "root", "private": true }"#),
        ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n"),
        ("pnpm-lock.yaml", "lockfileVersion: '9.0'\n"),
        (
            "packages/lib/package.json",
            r#"{ "name": "@demo/lib", "exports": { ".": "./src/index.ts", "./extra": "./src/extra.ts" } }"#,
        ),
        ("packages/lib/src/index.ts", "export * from './helper';"),
        ("packages/lib/src/helper.ts", ""),
        ("packages/lib/src/extra.ts", ""),
        ("packages/lib/src/unused.ts", ""),
        (
            "packages/built/package.json",
            r#"{ "name": "@demo/built", "main": "dist/index.js", "types": "dist/index.d.ts" }"#,
        ),
        ("packages/built/src/index.ts", ""),
        (
            "packages/app/package.json",
            r#"{ "name": "@demo/app", "dependencies": { "@demo/lib": "workspace:*", "@demo/built": "workspace:*", "react": "^19" } }"#,
        ),
        (
            "packages/app/src/w.test.ts",
            "import { x } from '@demo/lib';\nimport e from '@demo/lib/extra';\nimport React from 'react';",
        ),
        ("packages/app/src/b.test.ts", "import b from '@demo/built';"),
    ]);
    assert_eq!(
        deps(&projects, "packages/app/src/w.test.ts"),
        set(&[
            "packages/app/package.json",
            "packages/app/src/w.test.ts",
            "packages/lib/package.json",
            "packages/lib/src/extra.ts",
            "packages/lib/src/helper.ts",
            "packages/lib/src/index.ts",
        ])
    );
    // No entry point is in git (a built `dist/`): every file of the package.
    let built = deps(&projects, "packages/app/src/b.test.ts");
    assert!(built.contains("packages/built/src/index.ts"));
    assert!(built.contains("packages/built/package.json"));
    let app = project(&projects, "packages/app");
    for file in [
        "package.json",
        "pnpm-workspace.yaml",
        "pnpm-lock.yaml",
        "packages/app/package.json",
    ] {
        assert!(app.global_files.contains(file), "missing {file}");
    }
}

#[test]
fn file_dependencies_resolve_like_workspace_packages() {
    let projects = discover(&[
        (
            "app/package.json",
            r#"{ "name": "app", "dependencies": { "shared": "file:../shared" } }"#,
        ),
        ("app/a.test.js", "const s = require('shared');"),
        ("shared/package.json", r#"{ "main": "lib.js" }"#),
        ("shared/lib.js", ""),
    ]);
    assert!(deps(&projects, "app/a.test.js").contains("shared/lib.js"));
}

#[test]
fn mocks_are_dependencies() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "src/m.test.ts",
            "vi.mock('./service', () => ({}));\njest.mock('./api');\njest.mock('axios');",
        ),
        ("src/service.ts", ""),
        ("src/api.ts", ""),
        ("src/__mocks__/api.ts", "import { fake } from '../fake';"),
        ("src/fake.ts", ""),
        ("__mocks__/axios.js", ""),
        ("src/unused.ts", ""),
    ]);
    // `axios` is not a dependency and no alias is configured: third-party,
    // with its package mock.
    assert_eq!(
        deps(&projects, "src/m.test.ts"),
        set(&[
            "__mocks__/axios.js",
            "package.json",
            "src/__mocks__/api.ts",
            "src/api.ts",
            "src/fake.ts",
            "src/m.test.ts",
            "src/service.ts",
        ])
    );
}

#[test]
fn import_meta_glob_resolves_against_the_files() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "src/g.test.ts",
            "const pages = import.meta.glob('./pages/**/*.{ts,tsx}');\nconst one = import.meta.glob(['/content/*.md', '!/content/skip.md']);",
        ),
        ("src/pages/a.ts", ""),
        ("src/pages/nested/b.tsx", ""),
        ("src/pages/c.css", ""),
        ("content/x.md", ""),
        ("content/skip.md", ""),
        ("src/other.ts", ""),
    ]);
    // A negative pattern is ignored: the set may only grow.
    assert_eq!(
        deps(&projects, "src/g.test.ts"),
        set(&[
            "content/skip.md",
            "content/x.md",
            "package.json",
            "src/g.test.ts",
            "src/pages/a.ts",
            "src/pages/nested/b.tsx",
        ])
    );
}

#[test]
fn non_literal_imports_and_alias_globs_make_the_unit_global() {
    let projects = discover(&[
        ("package.json", PKG),
        ("src/a.test.ts", "const m = await import(name);"),
        ("src/b.test.ts", "import { helper } from './helper';"),
        (
            "src/helper.ts",
            "module.exports = require(process.env.IMPL);",
        ),
        (
            "src/c.test.ts",
            "const g = import.meta.glob('@/pages/*.ts');",
        ),
        ("src/d.test.ts", "export {};"),
    ]);
    assert!(is_global(&projects, "src/a.test.ts"));
    // Reached through another file.
    assert!(is_global(&projects, "src/b.test.ts"));
    assert!(is_global(&projects, "src/c.test.ts"));
    assert!(!is_global(&projects, "src/d.test.ts"));
}

#[test]
fn alias_config_makes_unknown_specifiers_global() {
    let base = [
        (
            "package.json",
            r#"{ "name": "demo", "dependencies": { "react": "^19" }, "devDependencies": { "vitest": "^2" } }"#,
        ),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
        ),
        (
            "src/known.test.ts",
            "import { x } from '@/x';\nimport React from 'react';\nimport fs from 'node:fs';\nimport path from 'path';",
        ),
        ("src/x.ts", ""),
        ("src/unknown.test.ts", "import thing from '~thing';"),
    ];
    // Without an alias config an unknown bare name is third-party.
    let projects = discover(&base);
    assert!(!is_global(&projects, "src/unknown.test.ts"));
    assert!(deps(&projects, "src/known.test.ts").contains("src/x.ts"));

    let mut with_alias = base.to_vec();
    with_alias.push((
        "vitest.config.ts",
        "import { defineConfig } from 'vitest/config';\nexport default defineConfig({ resolve: { alias: { '~thing': './src/thing.ts' } } });",
    ));
    let projects = discover(&with_alias);
    assert!(is_global(&projects, "src/unknown.test.ts"));
    // Relative, tsconfig, dependency and built-in specifiers stay exact.
    assert!(deps(&projects, "src/known.test.ts").contains("src/x.ts"));

    let mut with_mapper = base.to_vec();
    with_mapper.push((
        "jest.config.js",
        "module.exports = { moduleNameMapper: { '^~(.*)$': '<rootDir>/src/$1' } };",
    ));
    let projects = discover(&with_mapper);
    assert!(is_global(&projects, "src/unknown.test.ts"));
    assert!(!is_global(&projects, "src/known.test.ts"));
}

#[test]
fn component_files_are_parsed_through_their_scripts() {
    let projects = discover(&[
        ("package.json", PKG),
        ("src/c.test.ts", "import Comp from './Comp.vue';"),
        (
            "src/Comp.vue",
            "<template><p>Don't {{ msg }}</p></template>\n<script setup lang=\"ts\">\nimport { util } from './util';\n</script>\n",
        ),
        ("src/util.ts", ""),
    ]);
    assert_eq!(
        deps(&projects, "src/c.test.ts"),
        set(&[
            "package.json",
            "src/Comp.vue",
            "src/c.test.ts",
            "src/util.ts"
        ])
    );
}

// ---------------------------------------------------------------------------
// Global files
// ---------------------------------------------------------------------------

#[test]
fn global_files_hold_manifests_locks_configs_and_setup_files() {
    let projects = discover(&[
        (
            "package.json",
            r#"{ "name": "demo", "devDependencies": { "vitest": "^2", "@vitejs/plugin-react": "^4" } }"#,
        ),
        ("package-lock.json", "{}"),
        ("yarn.lock", ""),
        ("tsconfig.json", "{}"),
        ("tsconfig.node.json", "{}"),
        (
            "vitest.config.ts",
            r#"import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import { local } from './build/plugin';
export default defineConfig({
  plugins: [react(), local()],
  test: {
    environment: 'jsdom',
    setupFiles: ['./test/setup.ts', path.resolve(__dirname, 'test', 'extra.ts')],
    globalSetup: './test/global.ts',
  },
});"#,
        ),
        (
            "build/plugin.ts",
            "export const local = () => ({ transform(code) { return code; } });",
        ),
        ("test/setup.ts", "import './matchers';"),
        ("test/matchers.ts", ""),
        ("test/extra.ts", ""),
        ("test/global.ts", ""),
        ("src/types/env.d.ts", ""),
        ("src/a.test.ts", "export {};"),
        ("src/unrelated.ts", ""),
    ]);
    let root = project(&projects, "");
    assert_eq!(
        root.global_files,
        set(&[
            "build/plugin.ts",
            "package-lock.json",
            "package.json",
            "src/types/env.d.ts",
            "test/extra.ts",
            "test/global.ts",
            "test/matchers.ts",
            "test/setup.ts",
            "tsconfig.json",
            "tsconfig.node.json",
            "vitest.config.ts",
            "yarn.lock",
        ])
    );
    assert!(!is_global(&projects, "src/a.test.ts"));
}

#[test]
fn non_literal_or_missing_setup_files_make_every_unit_global() {
    let projects = discover(&[
        ("package.json", PKG),
        (
            "vitest.config.ts",
            "const setup = ['./setup.ts'];\nexport default { test: { setupFiles: setup } };",
        ),
        ("setup.ts", ""),
        ("src/a.test.ts", "export {};"),
        ("src/b.test.ts", "export {};"),
    ]);
    assert!(is_global(&projects, "src/a.test.ts"));
    assert!(is_global(&projects, "src/b.test.ts"));

    let projects = discover(&[
        ("package.json", PKG),
        (
            "vitest.config.ts",
            "export default { test: { setupFiles: ['./missing-setup.ts'] } };",
        ),
        ("src/a.test.ts", "export {};"),
    ]);
    assert!(is_global(&projects, "src/a.test.ts"));
}

#[test]
fn jest_config_in_package_json_names_setup_files() {
    let projects = discover(&[
        (
            "package.json",
            r#"{
  "name": "demo",
  "devDependencies": { "jest": "^29", "ts-jest": "^29" },
  "jest": {
    "preset": "ts-jest",
    "testEnvironment": "node",
    "setupFilesAfterEnv": ["<rootDir>/jest.setup.ts"],
    "transform": { "^.+\\.svg$": "<rootDir>/svg-transform.js" }
  }
}"#,
        ),
        ("jest.setup.ts", "import './helpers/dom';"),
        ("helpers/dom.ts", ""),
        ("svg-transform.js", ""),
        ("src/a.test.ts", "export {};"),
    ]);
    let root = project(&projects, "");
    for file in ["jest.setup.ts", "helpers/dom.ts", "svg-transform.js"] {
        assert!(root.global_files.contains(file), "missing {file}");
    }
    assert!(!is_global(&projects, "src/a.test.ts"));
}

#[test]
fn invalid_package_json_makes_every_unit_global() {
    let projects = discover(&[
        ("package.json", "{ not json"),
        ("src/a.test.ts", "export {};"),
    ]);
    assert!(is_global(&projects, "src/a.test.ts"));
}

// ---------------------------------------------------------------------------
// With the engine
// ---------------------------------------------------------------------------

#[test]
fn a_changed_dependency_selects_only_the_units_that_reach_it() {
    let before: [(&str, &str); 5] = [
        ("package.json", PKG),
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "export const b = 1;"),
        ("src/a.test.ts", "import { a } from './a';"),
        ("src/b.test.ts", "import { b } from './b.js';"),
    ];
    let (dir, universe) = repo(&before);
    let graph = JsGraph::with_toolchain(NODE);
    let projects = graph.discover(&universe, dir.path()).unwrap();
    let mut store = PassStore::empty(dir.path().join("passes.json"));
    let first = select(&projects, &universe, &[], &[], &store, false);
    assert_eq!(first.selected.len(), 2);
    for choice in &first.selected {
        store.record_result(choice, true, "1111111111", "2026-12-16T20:00:00Z");
    }
    let again = select(&projects, &universe, &[], &[], &store, false);
    assert!(again.selected.is_empty());

    let mut after = before;
    after[2] = ("src/b.ts", "export const b = 2;");
    let (dir2, universe2) = repo(&after);
    let projects2 = graph.discover(&universe2, dir2.path()).unwrap();
    let selection = select(&projects2, &universe2, &[], &[], &store, false);
    assert_eq!(selection.selected_ids(), vec!["js:src/b.test.ts"]);
    assert_eq!(
        selection.selected[0].reason,
        Reason::Changed {
            paths: vec!["src/b.ts".to_string()],
            more: 0
        }
    );
}

// ---------------------------------------------------------------------------
// Test files that only the runner names (DEC-081)
// ---------------------------------------------------------------------------

/// The inputs of the question for every project that is asked, by directory.
fn requests(files: &[(&str, &str)]) -> BTreeMap<String, BTreeMap<String, String>> {
    let (dir, universe) = repo(files);
    JsGraph::with_toolchain(NODE)
        .list_requests(&universe, dir.path())
        .unwrap()
        .into_iter()
        .map(|request| (request.dir, request.inputs))
        .collect()
}

/// [`discover`] in a git repository whose runners listed `lists`
/// (project directory, files).
fn discover_listed(files: &[(&str, &str)], lists: &[(&str, &[&str])]) -> Vec<Project> {
    let (dir, universe) = repo(files);
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let phase_dir = Repo::discover(dir.path()).unwrap().phase_dir();
    let mut store = PassStore::load(&phase_dir).unwrap();
    for (project, files) in lists {
        let list = TestList {
            files: set(files),
            ..TestList::default()
        };
        store.record_test_list(Stack::Js, project, list);
    }
    store.save().unwrap();
    JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap()
}

/// `(project directory, unit id, target)` of every unit.
fn units(projects: &[Project]) -> Vec<(&str, &str, &str)> {
    projects
        .iter()
        .flat_map(|project| &project.units)
        .map(|unit| {
            (
                unit.project_dir.as_str(),
                unit.id.as_str(),
                unit.run.target.as_str(),
            )
        })
        .collect()
}

#[test]
fn projects_that_use_vitest_or_jest_are_asked_even_without_a_known_test() {
    let asked = requests(&[
        ("package.json", PKG),
        ("by-name/package.json", r#"{ "name": "by-name" }"#),
        ("by-name/a.test.js", "export {};"),
        (
            "by-dep/package.json",
            r#"{ "dependencies": { "jest": "^29.0.0" } }"#,
        ),
        (
            "by-key/package.json",
            r#"{ "jest": { "testMatch": ["**/*.js"] } }"#,
        ),
        ("by-config/package.json", "{}"),
        ("by-config/jest.config.js", "module.exports = {};"),
        ("by-vite/package.json", "{}"),
        ("by-vite/vite.config.ts", "export default {};"),
        (
            "no-runner/package.json",
            r#"{ "peerDependencies": { "vitest": "*" } }"#,
        ),
        ("no-runner/index.js", "module.exports = 1;"),
    ]);
    let dirs: Vec<&str> = asked.keys().map(String::as_str).collect();
    assert_eq!(
        dirs,
        ["", "by-config", "by-dep", "by-key", "by-name", "by-vite"]
    );
    assert!(requests(&[("package.json", "{}"), ("a.js", "")]).is_empty());
}

#[test]
fn the_answer_depends_on_file_names_and_on_the_content_of_configs() {
    let config =
        "import { include } from './tools/include.js'; export default { test: { include } };";
    let asked = requests(&[
        ("package.json", PKG),
        ("package-lock.json", "{}"),
        ("web/package.json", PKG),
        ("web/vitest.config.js", config),
        (
            "web/tools/include.js",
            "export const include = ['checks/*.js'];",
        ),
        ("web/checks/a.js", "import '../src/a';"),
        ("web/src/a.ts", "export const a = 1;"),
        ("web/vitest.setup.ts", "import './src/a';"),
        ("web/inner/vitest.unit.config.ts", "export default {};"),
        ("other/b.js", "export {};"),
    ]);
    let web = &asked["web"];
    let of = |content: &str| blob(content);
    let expected: BTreeMap<String, String> = [
        // The content of what decides about the files, here and above.
        ("package.json", of(PKG)),
        ("package-lock.json", of("{}")),
        ("web/package.json", of(PKG)),
        ("web/vitest.config.js", of(config)),
        (
            "web/tools/include.js",
            of("export const include = ['checks/*.js'];"),
        ),
        ("web/inner/vitest.unit.config.ts", of("export default {};")),
        // Only the name of everything else.
        ("web/checks/a.js", String::new()),
        ("web/src/a.ts", String::new()),
        ("web/vitest.setup.ts", String::new()),
    ]
    .into_iter()
    .map(|(path, state)| (path.to_string(), state))
    .collect();
    assert_eq!(*web, expected);
    // The runner of the root sees the files of every package.
    assert!(asked[""].contains_key("other/b.js"));
    assert!(asked[""].contains_key("web/checks/a.js"));
}

#[test]
fn a_config_that_may_load_any_file_makes_every_source_count() {
    let asked = requests(&[
        ("package.json", PKG),
        (
            "vitest.config.js",
            "const name = process.env.X; export default require(name);",
        ),
        ("src/a.ts", "export const a = 1;"),
        ("notes.txt", "text"),
    ]);
    assert_eq!(asked[""]["src/a.ts"], blob("export const a = 1;"));
    assert_eq!(asked[""]["notes.txt"], "");
}

#[test]
fn sources_with_tests_inside_count_when_the_config_names_them() {
    let source = "export const a = 1; if (import.meta.vitest) {}";
    let state = |config: &str| {
        let asked = requests(&[
            ("package.json", PKG),
            ("vitest.config.js", config),
            ("src/a.ts", source),
            ("src/b.ts", "export const b = 1;"),
        ]);
        (asked[""]["src/a.ts"].clone(), asked[""]["src/b.ts"].clone())
    };
    let none = (String::new(), String::new());
    assert_eq!(state("export default {};"), none);
    assert_eq!(
        state("export default { test: { includeSource: ['src/*.ts'] } };"),
        ("in-source".to_string(), String::new())
    );
}

#[test]
fn another_runner_is_another_question() {
    let (dir, universe) = repo(&[("package.json", PKG)]);
    let toolchain = |runner: Option<&str>| {
        JsGraph::with_toolchain(NODE)
            .with_runner(runner.map(str::to_string))
            .list_requests(&universe, dir.path())
            .unwrap()[0]
            .toolchain
            .clone()
    };
    assert_eq!(toolchain(None), toolchain(None));
    assert_ne!(toolchain(None), toolchain(Some("npx vitest --config b.js")));
    assert!(toolchain(None).contains(NODE));
}

#[test]
fn a_listed_file_gets_a_unit_like_the_others() {
    let projects = discover_listed(
        &[
            ("package.json", PKG),
            ("src/a.ts", "export const a = 1;"),
            ("src/a.test.ts", "import './a';"),
            ("checks/my a.js", "import '../src/a';"),
        ],
        // `gone.js` was deleted since; the named test is not listed.
        &[("", &["checks/my a.js", "checks/gone.js"])],
    );
    assert_eq!(
        units(&projects),
        [
            ("", "js:checks/my%20a.js", "checks/my a.js"),
            ("", "js:src/a.test.ts", "src/a.test.ts"),
        ]
    );
    assert_eq!(
        deps(&projects, "checks/my%20a.js"),
        set(&["checks/my a.js", "src/a.ts", "package.json"])
    );
    assert_eq!(project(&projects, "").toolchain, NODE);
}

#[test]
fn a_listed_file_belongs_to_the_nearest_project_whose_runner_listed_it() {
    let files = [
        ("package.json", PKG),
        ("packages/a/package.json", PKG),
        ("packages/a/checks/x.js", "export {};"),
        ("packages/b/package.json", "{}"),
        ("packages/b/checks/y.js", "export {};"),
        ("packages/b/z.test.js", "export {};"),
        ("shared/checks/s.js", "export {};"),
    ];
    let everything: &[&str] = &[
        "packages/a/checks/x.js",
        "packages/b/checks/y.js",
        "packages/b/z.test.js",
    ];
    let projects = discover_listed(
        &files,
        &[
            ("", everything),
            (
                "packages/a",
                &["packages/a/checks/x.js", "shared/checks/s.js"],
            ),
            // No longer a project.
            ("packages/old", &["shared/checks/s.js"]),
        ],
    );
    assert_eq!(
        units(&projects),
        [
            // Only the root's runner knows it, so only that one runs it.
            ("", "js:packages/b/checks/y.js", "packages/b/checks/y.js"),
            ("packages/a", "js:packages/a/checks/x.js", "checks/x.js"),
            (
                "packages/a",
                "js:shared/checks/s.js",
                "../../shared/checks/s.js"
            ),
            // Known by its name: it stays with its own package.
            ("packages/b", "js:packages/b/z.test.js", "z.test.js"),
        ]
    );
}

#[test]
fn answers_are_kept_per_stack_and_project_next_to_the_passes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("passes.json");
    let list = |file: &str| TestList {
        digest: "d".to_string(),
        files: set(&[file]),
        at: "2026-12-27T00:00:00Z".to_string(),
        ..TestList::default()
    };
    let mut one = PassStore::load_file(&path).unwrap();
    let mut two = PassStore::load_file(&path).unwrap();
    one.record_test_list(Stack::Js, "web", list("web/a.js"));
    assert!(one.is_dirty());
    one.save().unwrap();
    assert!(!one.is_dirty());
    // Another run that loaded the file before keeps the answer.
    two.record_test_list(Stack::Python, "web", list("web/a.py"));
    two.save().unwrap();

    let stored = PassStore::load_file(&path).unwrap();
    assert_eq!(stored.test_list(Stack::Js, "web"), Some(&list("web/a.js")));
    assert_eq!(
        stored.test_list(Stack::Python, "web"),
        Some(&list("web/a.py"))
    );
    assert_eq!(stored.test_list(Stack::Js, ""), None);
    // Without a repository there is no store to read.
    assert!(listed_files(Path::new("no such folder"), Stack::Js).is_empty());
}

// ---------------------------------------------------------------------------
// JSONC
// ---------------------------------------------------------------------------

#[test]
fn jsonc_reads_comments_and_trailing_commas() {
    let value = jsonc::parse(
        "\u{feff}{\n  // line\n  \"a\": \"http://x/*not a comment*/\", /* block */\n  \"b\": [1, 2,],\n  \"c\": { \"d\": \"\\\"//\\\"\", },\n}\n",
    )
    .unwrap();
    assert_eq!(value["a"], "http://x/*not a comment*/");
    assert_eq!(value["b"], serde_json::json!([1, 2]));
    assert_eq!(value["c"]["d"], "\"//\"");
    assert!(jsonc::parse("{ \"a\": }").is_err());
    assert_eq!(jsonc::strip("[1,\n]"), "[1 \n]");
}
