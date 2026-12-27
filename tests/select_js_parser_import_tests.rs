//! Tests for the JS/TS import graph of `phase test-changed` (T-183): test

#[path = "support/select_js.rs"]
mod support;

use phase::select::Stack;
use phase::select::js::{NODE_UNAVAILABLE, is_test_file, parse_source};
use support::*;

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
