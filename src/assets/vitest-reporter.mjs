// Loaded by `phase test-changed` beside Vitest's JSON reporter when several test
// files share one call (DEC-084). At the end of the run it writes what phase
// needs to tell the test files apart: the worker that ran each one, and the
// modules that Vitest loaded, with their imports. It prints nothing, and an
// error in here never fails the run: phase then runs each file alone.
//
// A file that phase could not tell apart from the others does not run in the
// shared call at all. phase never changes the pool of the project.

import { writeFileSync } from "node:fs";
import { dirname, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

// This file is <folder of the call>/node_modules/phase-vitest-reporter.mjs.
const REPORT = join(dirname(dirname(fileURLToPath(import.meta.url))), "vitest-files.json");

// Why Vitest runs the files of a project in a way that phase cannot split.
function reasonAlone(config) {
  if (config.browser?.enabled) return "browser mode";
  if (config.pool !== "forks") return `the pool is ${config.pool}, not forks`;
  if (config.isolate === false) return "isolate is false";
  if (config.experimental?.viteModuleRunner === false) return "viteModuleRunner is false";
  return undefined;
}

// The path of a module on the disk. Plugins also make modules without a file:
// "\0name", "virtual:name", and on Windows "/name" without a drive.
function pathOf(file) {
  if (typeof file !== "string" || file.includes("\0") || !isAbsolute(file)) return null;
  return process.platform === "win32" && /^[\\/](?![\\/])/.test(file) ? null : file;
}

// The copy of a module that Vitest writes to the disk for its worker processes.
// Vitest 4 has two names for it.
function copyOf(node) {
  const copy = node.transformResult?.__vitestTmp ?? node.transformResult?._vitest_tmp;
  return typeof copy === "string" ? copy : null;
}

// Every module of the graphs as [file, copy, numbers of the modules it imports],
// and the number of each module.
function listModules(graphs) {
  const numbers = new Map();
  const found = [];
  const numberOf = (node) => {
    let number = numbers.get(node);
    if (number === undefined) {
      number = found.length;
      numbers.set(node, number);
      found.push({ node, imports: new Set() });
    }
    return number;
  };
  for (const graph of graphs) {
    for (const nodes of graph.fileToModulesMap.values()) nodes.forEach(numberOf);
  }
  // The list grows while it is read, so every module is reached once.
  for (let number = 0; number < found.length; number++) {
    const { node, imports } = found[number];
    for (const imported of node.importedModules ?? []) imports.add(numberOf(imported));
    // Some imports are only known to the module that was imported.
    for (const importer of node.importers ?? []) found[numberOf(importer)].imports.add(number);
  }
  const modules = found.map(({ node, imports }) => [pathOf(node.file), copyOf(node), [...imports]]);
  return { modules, numbers };
}

export default class PhaseReporter {
  alone = new Map();
  vitest = undefined;

  onInit(vitest) {
    try {
      this.vitest = vitest;
      for (const project of vitest.projects) this.leaveOut(project);
    } catch {
      // What still runs here is judged at the end.
    }
  }

  // Keeps the files of `project` that phase cannot tell apart out of the call.
  leaveOut(project) {
    const reason = reasonAlone(project.config);
    const find = project.globTestFiles.bind(project);
    project.globTestFiles = async (...filters) => {
      const found = await find(...filters);
      if (!Array.isArray(found?.testFiles)) return found;
      for (const file of found.typecheckTestFiles ?? []) this.alone.set(file, "type tests");
      if (reason) for (const file of found.testFiles) this.alone.set(file, reason);
      return { ...found, testFiles: reason ? [] : found.testFiles, typecheckTestFiles: [] };
    };
  }

  onTestRunEnd(testModules, errors, end) {
    let report;
    try {
      report = this.report(testModules, errors, end);
    } catch (error) {
      report = { error: String(error) };
    }
    try {
      writeFileSync(REPORT, JSON.stringify(report));
    } catch {
      // Without the file phase runs each test file alone.
    }
  }

  report(testModules, errors, end) {
    const servers = new Set([this.vitest.vite, ...this.vitest.projects.map(({ vite }) => vite)]);
    const graphs = new Set();
    for (const server of servers) {
      for (const environment of Object.values(server.environments)) graphs.add(environment.moduleGraph);
    }
    const { modules, numbers } = listModules(graphs);
    const tests = [];
    for (const test of testModules) {
      const pool = test.task?.pool;
      const reason = reasonAlone(test.project.config) ?? (pool && pool !== "forks" && `the pool is ${pool}, not forks`);
      if (reason) this.alone.set(test.moduleId, reason);
      const nodes = test.viteEnvironment?.moduleGraph.getModulesByFile(test.moduleId) ?? [];
      tests.push({
        file: test.moduleId,
        // Vitest 4 does not say it, and 0 means that no worker ran the file.
        worker: test.diagnostic().workerId || null,
        modules: [...nodes].map((node) => numbers.get(node)).filter((number) => number !== undefined),
      });
    }
    return {
      end,
      errors: errors?.length ?? 0,
      alone: [...this.alone],
      tests,
      modules,
      config: [...servers].flatMap((server) => server.config.configFileDependencies ?? []),
    };
  }
}
