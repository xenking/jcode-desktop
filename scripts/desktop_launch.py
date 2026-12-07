#!/usr/bin/env python3
"""Start a GUI app in its own responsibility group.

macOS attributes every process to the responsible process of its ancestors.
loginwindow's quit support terminates a dying foreground app's subordinate
processes, so a Desktop started by a long-lived daemon inherits the daemon's
group: if the Desktop dies without a clean quit, loginwindow can take the
daemon down with it. ``responsibility_spawnattrs_setdisclaim`` starts the child
as its own responsible process, so nothing that happens to the child reaches
the launcher or its ancestors.

The returned handle mirrors the Popen surface the verification supervisor uses
(``pid``, ``poll``, ``wait``, ``terminate``, ``kill``, ``returncode``).
"""

import ctypes
import errno
import os
import signal
import subprocess
import sys
import time

SUPPORTED = sys.platform == "darwin"

POSIX_SPAWN_SETSID = 0x0400
POSIX_SPAWN_CLOEXEC_DEFAULT = 0x4000

_libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True) if SUPPORTED else None


def _signature(name, restype, *argtypes):
    function = getattr(_libc, name)
    function.restype = restype
    function.argtypes = list(argtypes)
    return function


if SUPPORTED:
    _posix_spawn = _signature("posix_spawn", ctypes.c_int,
                              ctypes.POINTER(ctypes.c_int), ctypes.c_char_p, ctypes.c_void_p,
                              ctypes.c_void_p, ctypes.POINTER(ctypes.c_char_p),
                              ctypes.POINTER(ctypes.c_char_p))
    _attr_init = _signature("posix_spawnattr_init", ctypes.c_int, ctypes.POINTER(ctypes.c_void_p))
    _attr_destroy = _signature("posix_spawnattr_destroy", ctypes.c_int, ctypes.POINTER(ctypes.c_void_p))
    _attr_setflags = _signature("posix_spawnattr_setflags", ctypes.c_int,
                                ctypes.POINTER(ctypes.c_void_p), ctypes.c_short)
    _actions_init = _signature("posix_spawn_file_actions_init", ctypes.c_int,
                               ctypes.POINTER(ctypes.c_void_p))
    _actions_destroy = _signature("posix_spawn_file_actions_destroy", ctypes.c_int,
                                  ctypes.POINTER(ctypes.c_void_p))
    _actions_adddup2 = _signature("posix_spawn_file_actions_adddup2", ctypes.c_int,
                                  ctypes.POINTER(ctypes.c_void_p), ctypes.c_int, ctypes.c_int)
    _actions_addopen = _signature("posix_spawn_file_actions_addopen", ctypes.c_int,
                                  ctypes.POINTER(ctypes.c_void_p), ctypes.c_int,
                                  ctypes.c_char_p, ctypes.c_int, ctypes.c_ushort)
    # macOS 13+ has the _np form; the plain name only exists from macOS 26.
    _actions_addchdir = _signature("posix_spawn_file_actions_addchdir_np", ctypes.c_int,
                                   ctypes.POINTER(ctypes.c_void_p), ctypes.c_char_p)
    _setdisclaim = _signature("responsibility_spawnattrs_setdisclaim", ctypes.c_int,
                              ctypes.POINTER(ctypes.c_void_p), ctypes.c_int)
    _responsible_pid = _signature("responsibility_get_pid_responsible_for_pid", ctypes.c_int,
                                  ctypes.c_int)


def responsible_pid(pid):
    """The process macOS holds responsible for ``pid``; a group root reports itself."""
    if not SUPPORTED:
        raise OSError(errno.ENOTSUP, "responsibility disclaim is macOS-only")
    value = _responsible_pid(pid)
    if value < 0:
        raise OSError(-value, "responsibility_get_pid_responsible_for_pid")
    return value


class DisclaimedProcess:
    """A spawned child in its own responsibility group, with Popen's handle surface."""

    def __init__(self, argv, pid):
        self.args = list(argv)
        self.pid = pid
        self._status = None

    @property
    def returncode(self):
        if self._status is None:
            return None
        return self._status

    def poll(self):
        if self._status is not None:
            return self._status
        try:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
        except ChildProcessError:
            pid, status = self.pid, 0
        if pid == 0:
            return None
        self._status = _exit_status(status)
        return self._status

    def wait(self, timeout=None):
        deadline = None if timeout is None else time.monotonic() + timeout
        while True:
            code = self.poll()
            if code is not None:
                return code
            if deadline is not None and time.monotonic() >= deadline:
                raise subprocess.TimeoutExpired(self.args, timeout)
            time.sleep(0.02)

    def send_signal(self, number):
        if self._status is not None:
            return
        try:
            os.kill(self.pid, number)
        except ProcessLookupError:
            pass

    def terminate(self):
        self.send_signal(signal.SIGTERM)

    def kill(self):
        self.send_signal(signal.SIGKILL)


def _exit_status(status):
    if os.WIFSIGNALED(status):
        return -os.WTERMSIG(status)
    return os.WEXITSTATUS(status)


def _strings(values):
    return [value if isinstance(value, bytes) else str(value).encode() for value in values]


def launch(argv, *, env, cwd, log):
    """Spawn ``argv`` disclaimed from this process's group, logging stdout and stderr to ``log``.

    ``log`` is an open file object. The child gets a new session and its own
    responsibility group, so terminating it cannot reach this process or its
    ancestors. Raises OSError when the platform or the spawn fails.
    """
    if not SUPPORTED:
        raise OSError(errno.ENOTSUP, "responsibility disclaim is macOS-only")
    argv = [str(value) for value in argv]
    if not argv:
        raise ValueError("launch requires a command")
    attr = ctypes.c_void_p()
    actions = ctypes.c_void_p()
    arguments = (ctypes.c_char_p * (len(argv) + 1))(*_strings(argv), None)
    environment = (ctypes.c_char_p * (len(env) + 1))(
        *_strings(f"{key}={value}" for key, value in env.items()), None)
    pid = ctypes.c_int(0)
    if _attr_init(ctypes.byref(attr)) != 0:
        raise OSError(ctypes.get_errno(), "posix_spawnattr_init")
    try:
        error = _setdisclaim(ctypes.byref(attr), 1)
        if error != 0:
            raise OSError(error, "responsibility_spawnattrs_setdisclaim")
        error = _attr_setflags(ctypes.byref(attr), POSIX_SPAWN_SETSID | POSIX_SPAWN_CLOEXEC_DEFAULT)
        if error != 0:
            raise OSError(error, "posix_spawnattr_setflags")
        if _actions_init(ctypes.byref(actions)) != 0:
            raise OSError(ctypes.get_errno(), "posix_spawn_file_actions_init")
        try:
            for call, description in (
                (lambda: _actions_addopen(ctypes.byref(actions), 0, b"/dev/null", os.O_RDONLY, 0),
                 "posix_spawn_file_actions_addopen"),
                (lambda: _actions_adddup2(ctypes.byref(actions), log.fileno(), 1),
                 "posix_spawn_file_actions_adddup2"),
                (lambda: _actions_adddup2(ctypes.byref(actions), log.fileno(), 2),
                 "posix_spawn_file_actions_adddup2"),
                (lambda: _actions_addchdir(ctypes.byref(actions), os.fsencode(cwd)),
                 "posix_spawn_file_actions_addchdir_np"),
            ):
                error = call()
                if error != 0:
                    raise OSError(error, description)
            error = _posix_spawn(ctypes.byref(pid), os.fsencode(argv[0]), ctypes.byref(actions),
                                 ctypes.byref(attr), arguments, environment)
            if error != 0:
                raise OSError(error, f"posix_spawn {argv[0]}")
        finally:
            _actions_destroy(ctypes.byref(actions))
    finally:
        _attr_destroy(ctypes.byref(attr))
    return DisclaimedProcess(argv, pid.value)
