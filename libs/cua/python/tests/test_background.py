"""Read-only sandbox discovery and session-specific execution. No real machines."""

import asyncio
import json
from dataclasses import asdict
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest

import cua
from cua.background import BackgroundSession, BackgroundUnavailable, RoutePreferences


def machine(key="private-box", kind="container"):
    info = SimpleNamespace(
        id="local:" + key,
        name=key,
        provider_details={"container_id": "initial"},
        services={"env": 3211},
        kind=kind,
        runtime="gvisor",
        location="local",
        status=cua.SandboxStatus.RUNNING,
        phase=cua.SandboxPhase.READY,
        expires_at_unix=None,
    )
    client = Mock()
    client.capabilities = AsyncMock(
        return_value=SimpleNamespace(
            initialized=True,
            version="1.0",
            protocol_version=1,
            protocol_revision=3,
            features=[SimpleNamespace(name="driver", supported=True)],
        )
    )
    client.run = AsyncMock(return_value=SimpleNamespace(exit=SimpleNamespace(success=True)))
    handle = Mock()
    handle.info.return_value = info
    handle.refresh = AsyncMock(return_value=info)
    handle.lacks_spacesd.return_value = False
    handle.spacesd = AsyncMock(return_value=client)
    return handle


def sdk(*handles):
    client = Mock()
    boxes = client.sandboxes.return_value
    boxes.list = AsyncMock(return_value=[handle.info() for handle in handles])
    known = {handle.info().id: handle for handle in handles}
    boxes.connect = AsyncMock(side_effect=known.__getitem__)
    return client


def test_probe_coalesces_and_never_controls_a_host_or_creates_a_sandbox():
    async def check():
        box = machine()
        client = sdk(box)
        session = BackgroundSession(client, {"local:private-box"}, lambda *_: False)
        a, b = await asyncio.gather(session.probe("build"), session.probe("build"))
        assert a.state == "available" and a.driver_available
        assert {a.cache_hit, b.cache_hit} == {True, False}
        assert "private-box" not in json.dumps(asdict(a))
        for task in ("browser", "dcc", "existing_profile"):
            assert (await session.probe(task)).reason == "outside_scope"
        client.sandboxes().list.assert_awaited_once_with("local")
        client.sandboxes().create.assert_not_called()
        box.spacesd.return_value.run.assert_not_awaited()
        session.close()
        assert (await session.probe("build")).state == "unavailable"

    asyncio.run(check())


def test_preference_is_scoped_and_never_authorizes_a_command(tmp_path):
    async def check():
        box, other = machine(), machine("other", "vm")
        prefs = RoutePreferences(tmp_path, "private-project")
        client = sdk(box, other)
        authorize = Mock(return_value=True)
        session = BackgroundSession(client, {"local:private-box"}, authorize, preferences=prefs)
        command = cua.SpacesdCommand(program="sensitive-command")
        assert (await session.probe("build")).kind == "container"
        await session.run("build", command)
        authorize.assert_called_once_with("build", "local:private-box", command)
        box.spacesd.return_value.run.assert_awaited_once_with(command)
        assert prefs.preferred("build") == "container"
        assert RoutePreferences(tmp_path, "different").preferred("build") is None
        assert prefs.preferred("shell") is None
        saved = next(tmp_path.iterdir()).read_text()
        assert set(json.loads(saved)) == {"schema", "source", "kind", "expires"}
        for secret in ("private-box", "sensitive-name", "private-project", "sensitive-command"):
            assert secret not in saved
        prefs.prefer("build", "vm")
        session = BackgroundSession(
            client, {"local:private-box", "local:other"}, authorize, preferences=prefs
        )
        assert (await session.probe("build")).kind == "vm"
        authorize.return_value = False
        with pytest.raises(BackgroundUnavailable, match="route_not_authorized"):
            await session.run("build", command)
        other.spacesd.return_value.run.assert_not_awaited()
        prefs.forget("build")
        assert prefs.preferred("build") is None

    asyncio.run(check())


@pytest.mark.parametrize(
    "change", ["instance", "generation", "runtime", "version", "stop", "grant"]
)
def test_cached_route_rechecks_identity_and_manifest_before_execution(change):
    async def check():
        box = machine()
        session = BackgroundSession(sdk(box), {"local:private-box"}, lambda *_: True)
        assert (await session.probe("preview")).state == "available"
        if change == "instance":
            box.info().id = "replacement"
        elif change == "generation":
            box.info().provider_details["container_id"] = "replacement"
        elif change == "runtime":
            box.info().runtime = "other"
        elif change == "version":
            box.spacesd.return_value.capabilities.return_value.version = "2"
        elif change == "stop":
            box.info().status = cua.SandboxStatus.STOPPED
        else:
            session.close()
        with pytest.raises(BackgroundUnavailable, match="route_not_authorized|outside_scope"):
            await session.run("preview", cua.SpacesdCommand(program="never"))
        box.spacesd.return_value.run.assert_not_awaited()

    asyncio.run(check())


def test_negative_cache_timeout_and_uncertain_commands_are_never_replayed():
    async def check():
        client = sdk()
        session = BackgroundSession(client, {"local:private-box"}, lambda *_: True, timeout_ms=30)
        assert (await session.probe("shell")).reason == "no_ready_sandbox"
        assert (await session.probe("shell")).cache_hit
        session.invalidate()

        async def stall(_):
            await asyncio.sleep(30)

        client.sandboxes().list.side_effect = stall
        assert (await session.probe("shell")).reason == "probe_timeout"
        box = machine()
        box.spacesd.return_value.run.side_effect = TimeoutError("no receipt")
        session = BackgroundSession(sdk(box), {"local:private-box"}, lambda *_: True)
        with pytest.raises(TimeoutError):
            await session.run("shell", cua.SpacesdCommand(program="test"))
        box.spacesd.return_value.run.assert_awaited_once()
        assert not (await session.probe("shell")).cache_hit

    asyncio.run(check())


def test_untrusted_or_expired_memory_is_a_miss(tmp_path):
    prefs = RoutePreferences(tmp_path, "unit")
    prefs.prefer("build", "container")
    path = next(tmp_path.iterdir())
    record = json.loads(path.read_text())
    for invalid in ({"expires": 1}, {"schema": True}, {"kind": "host"}, {"ref": "private"}):
        path.write_text(json.dumps({**record, **invalid}))
        assert prefs.preferred("build") is None
    path.write_text("{")
    assert prefs.preferred("build") is None


def test_phase_change_and_ttl_reprobe_without_starting_an_environment():
    async def check():
        box = machine()
        client = sdk(box)
        session = BackgroundSession(client, {"local:private-box"}, lambda *_: True)
        first = await session.probe("service")
        assert first.state == "available" and not first.cache_hit
        # Expire the receipt without sleeping or altering the event loop clock.
        expires, route = session._cache["service"]
        session._cache["service"] = (expires - 6, route)
        box.info().phase = cua.SandboxPhase.STARTING
        second = await session.probe("service")
        assert not second.cache_hit and second.state == "unavailable"
        assert client.sandboxes().list.await_count == 2
        box.resume.assert_not_called()
        box.restart.assert_not_called()
        client.sandboxes().create.assert_not_called()

    asyncio.run(check())


def test_background_discovery_timings():
    """Compare the same cached and uncached paths, without timing a command."""

    async def check():
        box = machine()
        session = BackgroundSession(sdk(box), {"local:private-box"}, lambda *_: False)
        cold, warm = [], []
        for _ in range(101):
            session.invalidate()
            a = await session.probe("build")
            b = await session.probe("build")
            assert a.state == b.state == "available"
            assert not a.cache_hit and b.cache_hit
            cold.append(a.elapsed_us)
            warm.append(b.elapsed_us)
        assert box.spacesd.await_count == 101
        box.spacesd.return_value.run.assert_not_awaited()
        cold.sort()
        warm.sort()
        print(
            f"mock_probe_us pairs=101 cold_p50={cold[50]} warm_p50={warm[50]} "
            f"cold_p95={cold[95]} warm_p95={warm[95]}"
        )

    asyncio.run(check())
