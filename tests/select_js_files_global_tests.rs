//! Tests for the JS/TS import graph of `phase test-changed` (T-183): test

#[path = "support/select_js.rs"]
mod support;

use support::*;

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
