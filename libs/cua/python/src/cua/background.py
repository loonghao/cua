"""Session-local routing for commands on approved, already running local sandboxes.

This module does not start a daemon, provision machines or control host windows.
Pass the current task's sandbox IDs and policy check when opening the session.
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import platform
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Callable

from ._native import SandboxPhase, SandboxStatus, cua_sdk_version

if TYPE_CHECKING:
    from ._native import Cua, ProcessOutput, Sandbox, SandboxInfo, SpacesdClient, SpacesdCommand

_TASKS = frozenset(("build", "shell", "preview", "service"))
_KINDS = frozenset(("container", "vm", "microvm"))
_MAX_AGE = 7 * 86400


@dataclass(frozen=True)
class RouteReceipt:
    state: str
    reason: str
    cache_hit: bool
    elapsed_us: int
    kind: str | None = None
    driver_available: bool = False


class BackgroundUnavailable(RuntimeError):
    """No eligible route. The caller must not retry on the host desktop."""


class RoutePreferences:
    """Optional local memory of successful sandbox kinds, never a machine identity."""

    def __init__(self, directory: Path, scope: str):
        if not directory.is_absolute() or not scope.strip():
            raise ValueError("Use a private absolute directory and a workspace scope")
        self._directory = directory
        self._scope = (scope, platform.system(), platform.machine(), cua_sdk_version())

    def _path(self, task: str) -> Path:
        if task not in _TASKS:
            raise ValueError("Unsupported background task")
        key = hashlib.sha256(json.dumps([*self._scope, task]).encode()).hexdigest()
        return self._directory / f"route-{key}.json"

    def _read(self, task: str) -> dict | None:
        path = self._path(task)
        try:
            if path.is_symlink() or not path.is_file():
                return None
            with path.open("rb") as source:
                data = source.read(513)
            if len(data) > 512:
                return None
            record = json.loads(data)
            if (
                isinstance(record, dict)
                and set(record) == {"schema", "kind", "expires", "source"}
                and type(record["schema"]) is int
                and record["schema"] == 1
                and record["source"] in ("user", "successful_run")
                and record["kind"] in _KINDS
                and type(record["expires"]) is int
                and 0 < record["expires"] - time.time() <= _MAX_AGE
            ):
                return record
        except (OSError, ValueError, TypeError):
            pass
        return None

    def preferred(self, task: str) -> str | None:
        record = self._read(task)
        return record["kind"] if record else None

    def prefer(self, task: str, kind: str) -> None:
        """Prefer an approved machine kind for seven days, never expand scope."""
        self._write(task, kind, "user")

    def _remember(self, task: str, kind: str) -> None:
        record = self._read(task)
        if not record or record["source"] != "user":
            self._write(task, kind, "successful_run")

    def _write(self, task: str, kind: str, source: str) -> None:
        if kind not in _KINDS:
            raise ValueError("Unknown sandbox kind")
        path = self._path(task)
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        record = dict(schema=1, kind=kind, expires=int(time.time()) + _MAX_AGE, source=source)
        temporary = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
        try:
            with temporary:
                temporary.write(json.dumps(record).encode())
            os.replace(temporary.name, path)
        finally:
            Path(temporary.name).unlink(missing_ok=True)

    def forget(self, task: str) -> None:
        self._path(task).unlink(missing_ok=True)


def _identity(info: SandboxInfo) -> tuple:
    # A local name can be recycled. Compare the provider generation when
    # available. Service credentials and endpoint URLs never enter receipts.
    return (
        info.id,
        info.kind,
        info.runtime,
        info.location,
        info.name,
        info.provider_details.get("container_id"),
        info.services.get("env"),
    )


def _ready(info: SandboxInfo) -> bool:
    return (
        bool(info.name and info.runtime)
        and info.id == f"local:{info.name}"
        and info.location == "local"
        and info.kind in _KINDS
        and info.status == SandboxStatus.RUNNING
        and info.phase == SandboxPhase.READY
        and (info.expires_at_unix is None or info.expires_at_unix > time.time())
    )


@dataclass
class _Route:
    identity: tuple
    sandbox: Sandbox
    client: SpacesdClient
    manifest: tuple

    async def revalidate(self) -> bool:
        current = await self.sandbox.refresh()
        if not _ready(current) or _identity(current) != self.identity:
            return False
        return await _manifest(self.client) == self.manifest


async def _manifest(client: SpacesdClient) -> tuple | None:
    capabilities = await client.capabilities()
    if not capabilities.initialized or not capabilities.version:
        return None
    return (
        capabilities.version,
        capabilities.protocol_version,
        capabilities.protocol_revision,
        any(f.name == "driver" and f.supported for f in capabilities.features),
    )


class BackgroundSession:
    """Prefer a ready sandbox within a task grant. A miss never executes locally.

    The policy callback is invoked immediately before every command. Close this
    object when the task ends. A new task must supply its own approved IDs.
    """

    def __init__(
        self,
        client: Cua,
        approved_ids: set[str],
        authorize: Callable[[str, str, SpacesdCommand], bool],
        *,
        preferences: RoutePreferences | None = None,
        timeout_ms: int = 750,
    ):
        if type(timeout_ms) is not int or not 1 <= timeout_ms <= 5000:
            raise ValueError("Probe timeout must be between 1 and 5000 ms")
        self._client = client
        if not isinstance(approved_ids, (set, frozenset)) or any(
            not isinstance(key, str) or not key.startswith("local:") or not key[6:].strip()
            for key in approved_ids
        ):
            raise ValueError("Expected explicitly approved local sandbox references")
        self._approved = frozenset(approved_ids)
        self._authorize = authorize
        self._preferences = preferences
        self._timeout = timeout_ms
        self._lock = asyncio.Lock()
        self._cache: dict[str, tuple[float, _Route | None]] = {}
        self._closed = False
        self._generation = 0

    def invalidate(self) -> None:
        self._generation += 1
        self._cache.clear()

    def close(self) -> None:
        self._closed = True
        self.invalidate()

    async def _discover(self, task: str) -> _Route | None:
        boxes = self._client.sandboxes()
        available = [
            info for info in await boxes.list("local") if info.id in self._approved and _ready(info)
        ]
        preferred = self._preferences.preferred(task) if self._preferences else None
        available.sort(key=lambda info: (info.kind != preferred, info.id))
        for info in available:
            box = await boxes.connect(info.id)
            if (
                not _ready(box.info())
                or _identity(box.info()) != _identity(info)
                or box.lacks_spacesd()
            ):
                continue
            client = await box.spacesd(self._timeout)
            manifest = await _manifest(client)
            if manifest:
                return _Route(_identity(info), box, client, manifest)
        return None

    async def probe(self, task: str) -> RouteReceipt:
        started = time.perf_counter_ns()

        def receipt(state, reason, hit=False, route=None):
            return RouteReceipt(
                state,
                reason,
                hit,
                (time.perf_counter_ns() - started) // 1000,
                route.identity[1] if route else None,
                route.manifest[-1] if route else False,
            )

        if self._closed or task not in _TASKS or not self._approved:
            return receipt("unavailable", "outside_scope")
        generation = self._generation

        async def lookup():
            async with self._lock:
                if generation != self._generation:
                    return receipt("unavailable", "invalidated")
                expires, route = self._cache.get(task, (0, None))
                hit = time.monotonic() < expires
                if not hit:
                    route = await self._discover(task)
                    if generation != self._generation:
                        return receipt("unavailable", "invalidated")
                    self._cache[task] = (time.monotonic() + (5 if route else 1), route)
                if not route:
                    return receipt("unavailable", "no_ready_sandbox", hit)
                return receipt("available", "local_sandbox", hit, route)

        try:
            return await asyncio.wait_for(lookup(), self._timeout / 1000)
        except asyncio.TimeoutError:
            self.invalidate()
            return receipt("unknown", "probe_timeout")
        except Exception:
            self.invalidate()
            return receipt("unknown", "probe_failed")

    async def run(self, task: str, command: SpacesdCommand) -> ProcessOutput:
        generation = self._generation
        receipt = await self.probe(task)
        expires, route = self._cache.get(task, (0, None))
        if receipt.state != "available" or not route:
            raise BackgroundUnavailable(receipt.reason)
        try:
            current = await asyncio.wait_for(route.revalidate(), self._timeout / 1000)
            if not current or generation != self._generation or time.monotonic() >= expires:
                raise BackgroundUnavailable("route_not_authorized")
            allowed = self._authorize(task, route.identity[0], command)
            if allowed is not True or generation != self._generation or time.monotonic() >= expires:
                raise BackgroundUnavailable("route_not_authorized")
            result = await route.client.run(command)
        except BaseException:
            self.invalidate()
            raise
        if self._preferences and result.exit.success and generation == self._generation:
            try:
                self._preferences._remember(task, route.identity[1])
            except OSError:
                pass  # A memory write must never invite a command replay.
        return result
