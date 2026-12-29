"""Loaded by `phase test-changed` with `-p phase_pytest`. PYTEST_DONT_REWRITE

When pytest is asked to run named test files, it still looks at the attributes
of every file next to them and in each folder above them. The tracer of phase
cannot tell this from reading, so each of these files would become an input of
the test (GitHub #59). This plugin ignores them before pytest looks.

The plugin also notes which folders other code lists (GitHub #78). When
PHASE_PYTEST_LISTINGS names a file, the file gets the line `ok` and then one
line per listing by os.listdir or os.scandir: the absolute path as JSON, or `*`
for an open folder, which has no path. Listings by pytest itself and by the
import system's cache of folders are left out, and so is the search for plugins
before the first conftest.py is loaded. From reading alone, phase cannot
tell whether pytest or the code of a test listed the tests folder: the word rule
of DEC-085 finds glob or os.walk in nearly every imported module of a real
project, so one new test file ran 103 tests. phase reads this file back with
read_listings in src/select/python_run.rs.
"""

import json
import os
import sys

import pytest

_NAME = "phase_pytest"
_PROBE = "PHASE_PYTEST_PROBE"
_LISTINGS = "PHASE_PYTEST_LISTINGS"
_LISTING_EVENTS = ("os.listdir", "os.scandir")
_IMPORT_MODULES = ("importlib._bootstrap_external", "_frozen_importlib_external")

# True once pytest has loaded its plugins. Until then it looks for them in every
# folder of sys.path, also the project folder, and no code of a test has run.
_plugins_loaded = False


def _key(path):
    return os.path.normcase(os.path.abspath(path))


def _restore_environment():
    """Takes the folder of this file out of sys.path and PYTHONPATH again, so
    tests and the programs they start see the environment they had."""
    folder = os.path.dirname(os.path.abspath(__file__))
    own = _key(folder)
    for entry in [entry for entry in sys.path if entry and _key(entry) == own]:
        sys.path.remove(entry)
        sys.path_importer_cache.pop(entry, None)
    first, _, rest = os.environ.get("PYTHONPATH", "").partition(os.pathsep)
    if first and _key(first) == own:
        if rest:
            os.environ["PYTHONPATH"] = rest
        else:
            del os.environ["PYTHONPATH"]


def _append(path, line):
    with open(path, "a", encoding="utf-8") as out:
        out.write(line + "\n")


def _listing_line(args):
    """The line for one listing: the absolute path as JSON, or `*` for an open
    folder, which is a file descriptor and has no path."""
    target = args[0] if args else None
    if isinstance(target, int):
        return "*"
    if target is None:
        # os.listdir() and os.scandir() without a path list the current folder.
        target = os.getcwd()
    return json.dumps(os.path.abspath(os.fsdecode(target)))


def _note_listings():
    """Takes PHASE_PYTEST_LISTINGS out of the environment at once, writes `ok`
    to the file it named and notes in that file the folders other code lists."""
    path = os.environ.pop(_LISTINGS, "")
    if not path:
        return
    try:
        with open(path, "w", encoding="utf-8") as out:
            out.write("ok\n")
    except OSError:
        # Without `ok` phase reads no listings and keeps its word rule.
        return
    seen = set()

    def on_event(event, args):
        if event not in _LISTING_EVENTS:
            return
        try:
            frame = sys._getframe(1)
            name = frame.f_globals.get("__name__") or ""
            if name == "_pytest" or name.startswith("_pytest."):
                return
            if name in _IMPORT_MODULES and frame.f_code.co_name == "_fill_cache":
                return
            if not _plugins_loaded and name.startswith("importlib.metadata"):
                return
            line = _listing_line(args)
            if line not in seen:
                seen.add(line)
                _append(path, line)
        except Exception:
            # No exception may leave a listing; `*` says the list is not known.
            try:
                _append(path, "*")
            except Exception:
                pass

    sys.addaudithook(on_event)


_restore_environment()
_note_listings()

if os.environ.get(_PROBE):
    # phase only asks whether pytest can load this file.
    with open(os.environ[_PROBE], "w") as _answer:
        _answer.write("ok")
    os._exit(0)


@pytest.hookimpl(tryfirst=True)
def pytest_load_initial_conftests():
    global _plugins_loaded
    _plugins_loaded = True


def pytest_configure(config):
    # pytest-xdist hands the list of `-p` plugins to its workers, which could
    # not import this one any more. They collect without it.
    plugins = getattr(config.option, "plugins", None)
    if isinstance(plugins, list):
        plugins[:] = [name for name in plugins if name != _NAME]


class _Wanted:
    """The paths named on the command line, the folders above them and the
    __init__.py of these folders, from which pytest 7 makes its packages."""

    def __init__(self, config):
        self.paths = set()
        self.folders = []
        # False when an argument is no path: then nothing is ignored.
        self.known = bool(config.args) and not config.getoption("pyargs", False)
        for arg in config.args if self.known else ():
            path = os.path.abspath(
                os.path.join(str(config.invocation_params.dir), str(arg).split("::")[0])
            )
            if not os.path.exists(path):
                self.known = False
                return
            self._add(path)
            if "~" in path:
                # A short Windows name; a folder lists the long one.
                self._add(os.path.realpath(path))

    def _add(self, path):
        if os.path.isdir(path):
            self.folders.append(os.path.join(os.path.normcase(path), ""))
        while True:
            self.paths.add(os.path.normcase(path))
            parent = os.path.dirname(path)
            if parent == path:
                return
            self.paths.add(os.path.normcase(os.path.join(parent, "__init__.py")))
            path = parent

    def ignores(self, path):
        if not self.known:
            return False
        path = os.path.normcase(str(path))
        return path not in self.paths and not path.startswith(tuple(self.folders))


# Before pytest 7 the hook has no `collection_path`: collect as always.
if int(pytest.__version__.split(".")[0]) >= 7:
    _wanted = {}

    @pytest.hookimpl(tryfirst=True)
    def pytest_ignore_collect(collection_path, config):
        wanted = _wanted.get(config)
        if wanted is None:
            wanted = _wanted[config] = _Wanted(config)
        return True if wanted.ignores(collection_path) else None
