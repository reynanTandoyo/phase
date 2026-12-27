"""Loaded by `phase test-changed` with `-p phase_pytest`. PYTEST_DONT_REWRITE

When pytest is asked to run named test files, it still looks at the attributes
of every file next to them and in each folder above them. The tracer of phase
cannot tell this from reading, so each of these files would become an input of
the test (GitHub #59). This plugin ignores them before pytest looks.
"""

import os
import sys

import pytest

_NAME = "phase_pytest"
_PROBE = "PHASE_PYTEST_PROBE"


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


_restore_environment()

if os.environ.get(_PROBE):
    # phase only asks whether pytest can load this file.
    with open(os.environ[_PROBE], "w") as _answer:
        _answer.write("ok")
    os._exit(0)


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
