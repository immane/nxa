"""Scoped HTTP/SSE adapter for the experimental extension control API.

Standard library only: http.client, json, urllib.parse, codecs, re. No operator
bearer credential is accepted or sent. Discovery and capability checks gate
every operation before any request is made.
"""
from __future__ import annotations

import codecs
import copy
import http.client
import json
import re
import socket
import urllib.parse
from typing import Any, Callable, Iterable, Iterator

from .validate import (
    MAX_EVENT_BYTES,
    MAX_PROTOCOL_FRAME_BYTES,
    SchemaError,
    parse_json_strict,
    validate_cancel_response,
    validate_create_request,
    validate_create_response,
    validate_discovery,
    validate_projected_event,
    validate_queue_request,
    validate_queue_response,
    validate_restore_request,
    validate_restore_response,
    validate_snapshot,
    validate_steer_request,
    validate_steer_response,
    validate_submit_request,
    validate_submit_response,
)

MAX_RESPONSE_BYTES = MAX_PROTOCOL_FRAME_BYTES
BASE_URL = re.compile(r"^http://(127\.0\.0\.1|localhost)(:\d+)?/")
GRANT = re.compile(r"^[a-f0-9]{64}$")
INSTALLATION = re.compile(r"^[a-fA-F0-9]{64}$")


class HttpControlError(Exception):
    """Safe control error; never includes response bodies or credentials."""

    def __init__(self, code: str, status: int | None = None):
        super().__init__(code)
        self.code = code
        self.status = status


def _map_status(status: int) -> HttpControlError:
    if status == 401:
        return HttpControlError("unauthorized", status)
    if status == 403:
        return HttpControlError("forbidden", status)
    if status == 400:
        return HttpControlError("invalid", status)
    if status == 404:
        return HttpControlError("unsupported", status)
    if status == 409:
        return HttpControlError("conflict", status)
    if status == 429:
        return HttpControlError("limit", status)
    return HttpControlError("protocol", status)


class HttpClient:
    """Browser-safe-style client for the loopback scoped extension adapter."""

    def __init__(
        self,
        base_url: str,
        grant: str,
        installation: str,
        *,
        capabilities: dict[str, Any] | None = None,
        timeout: float = 30.0,
    ):
        normalized = base_url if base_url.endswith("/") else base_url + "/"
        if (
            not BASE_URL.match(normalized)
            or GRANT.fullmatch(grant) is None
            or INSTALLATION.fullmatch(installation) is None
        ):
            raise HttpControlError("invalid")
        try:
            parsed = urllib.parse.urlsplit(normalized)
        except ValueError:
            raise HttpControlError("invalid") from None
        if parsed.scheme != "http" or not parsed.hostname:
            raise HttpControlError("invalid")
        self.base_url = normalized
        self._host = parsed.hostname
        self._port = parsed.port or 80
        self.grant = grant
        self.installation = installation
        self.timeout = timeout
        self._capabilities: dict[str, Any] | None = None
        if capabilities is not None:
            try:
                self._capabilities = validate_discovery(capabilities)
            except SchemaError:
                raise HttpControlError("invalid") from None

    @property
    def capabilities(self) -> dict[str, Any] | None:
        return self._capabilities

    def _require_feature(self, feature: str) -> None:
        if self._capabilities is None or feature not in self._capabilities["features"]:
            raise HttpControlError("unsupported")

    def _headers(self, operation: str | None = None) -> dict[str, str]:
        headers = {
            "x-nxa-grant": self.grant,
            "x-nxa-installation": self.installation,
            "content-type": "application/json",
        }
        if operation is not None:
            headers["x-nxa-operation"] = operation
        return headers

    def _target(self, relative: str) -> str:
        url = urllib.parse.urljoin(self.base_url, relative)
        parts = urllib.parse.urlsplit(url)
        return parts.path + (f"?{parts.query}" if parts.query else "")

    def _connection(self, timeout: float | None) -> http.client.HTTPConnection:
        try:
            return http.client.HTTPConnection(
                self._host, self._port, timeout=self.timeout if timeout is None else timeout
            )
        except (OSError, ValueError):
            raise HttpControlError("protocol") from None

    def _call(
        self,
        method: str,
        relative: str,
        *,
        body: object | None = None,
        operation: str | None = None,
        timeout: float | None = None,
    ) -> Any:
        connection = self._connection(timeout)
        try:
            data = (
                None
                if body is None
                else json.dumps(body, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            )
            try:
                connection.request(
                    method,
                    self._target(relative),
                    body=data,
                    headers=self._headers(operation),
                )
                response = connection.getresponse()
            except (TimeoutError, socket.timeout):
                raise HttpControlError("interrupted") from None
            except (OSError, http.client.HTTPException):
                raise HttpControlError("protocol") from None
            status = response.status
            if not (200 <= status < 300):
                try:
                    response.read(1024)
                except (OSError, http.client.HTTPException):
                    pass
                raise _map_status(status)
            try:
                raw = response.read(MAX_RESPONSE_BYTES + 1)
            except (TimeoutError, socket.timeout):
                raise HttpControlError("interrupted") from None
            except (OSError, http.client.HTTPException):
                raise HttpControlError("protocol") from None
            if len(raw) > MAX_RESPONSE_BYTES:
                raise HttpControlError("limit")
            try:
                return parse_json_strict(raw.decode("utf-8", errors="strict"))
            except (UnicodeDecodeError, ValueError):
                raise HttpControlError("protocol", status) from None
        finally:
            connection.close()

    def discover(self, *, timeout: float | None = None) -> dict[str, Any]:
        value = self._call("GET", "extensions/v1/capabilities", timeout=timeout)
        try:
            discovery = validate_discovery(value)
        except SchemaError:
            raise HttpControlError("protocol") from None
        self._capabilities = discovery
        return discovery

    def create_session(
        self, request: dict[str, Any], operation_id: str, *, timeout: float | None = None
    ) -> dict[str, Any]:
        self._require_feature("session.create")
        try:
            body = validate_create_request(request)
        except SchemaError:
            raise HttpControlError("invalid") from None
        value = self._call(
            "POST",
            "extensions/v1/sessions",
            body=body,
            operation=operation_id,
            timeout=timeout,
        )
        try:
            return validate_create_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def submit(
        self,
        session: str,
        request: dict[str, Any],
        operation_id: str,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._require_feature("run.submit")
        try:
            body = validate_submit_request(request)
        except SchemaError:
            raise HttpControlError("invalid") from None
        value = self._call(
            "POST",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}/runs",
            body=body,
            operation=operation_id,
            timeout=timeout,
        )
        try:
            return validate_submit_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def snapshot(
        self, session: str, run: str, *, timeout: float | None = None
    ) -> dict[str, Any]:
        self._require_feature("run.snapshot")
        value = self._call(
            "GET",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}/snapshot"
            f"?run={urllib.parse.quote(run, safe='')}",
            timeout=timeout,
        )
        if not isinstance(value, dict):
            raise HttpControlError("protocol")
        if "session" in value and value["session"] != session:
            raise HttpControlError("protocol")
        candidate = {**value, "session": session}
        try:
            snapshot = validate_snapshot(candidate)
        except SchemaError:
            raise HttpControlError("protocol") from None
        if snapshot.get("run") != run:
            raise HttpControlError("protocol")
        return snapshot

    def cancel(
        self,
        session: str,
        run: str,
        operation_id: str,
        *,
        timeout: float | None = None,
    ) -> None:
        self._require_feature("run.cancel")
        value = self._call(
            "POST",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}"
            f"/runs/{urllib.parse.quote(run, safe='')}/cancel",
            body={},
            operation=operation_id,
            timeout=timeout,
        )
        try:
            validate_cancel_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def queue(
        self,
        session: str,
        request: dict[str, Any],
        submission_id: str,
        operation_id: str,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._require_feature("queue.add")
        try:
            validate_submit_request(request)
            body = validate_queue_request(
                {**request, "delivery": "queue", "submission_id": submission_id}
            )
        except SchemaError:
            raise HttpControlError("invalid") from None
        value = self._call(
            "POST",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}/runs",
            body=body,
            operation=operation_id,
            timeout=timeout,
        )
        try:
            return validate_queue_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def steer(
        self,
        session: str,
        run: str,
        request: dict[str, Any],
        submission_id: str,
        operation_id: str,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._require_feature("run.steer")
        try:
            validate_submit_request(request)
            body = validate_steer_request(
                {
                    **request,
                    "delivery": "steer",
                    "submission_id": submission_id,
                    "run": run,
                }
            )
        except SchemaError:
            raise HttpControlError("invalid") from None
        value = self._call(
            "POST",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}/runs",
            body=body,
            operation=operation_id,
            timeout=timeout,
        )
        try:
            return validate_steer_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def restore(
        self,
        session: str,
        request: dict[str, Any],
        operation_id: str,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._require_feature("session.restore")
        try:
            body = validate_restore_request(request)
        except SchemaError:
            raise HttpControlError("invalid") from None
        value = self._call(
            "POST",
            f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}/restore",
            body=body,
            operation=operation_id,
            timeout=timeout,
        )
        try:
            return validate_restore_response(value)
        except SchemaError:
            raise HttpControlError("protocol") from None

    def observe(
        self,
        session: str,
        run: str,
        on_event: Callable[[dict[str, Any]], None] | None = None,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._require_feature("run.observe")
        connection = self._connection(timeout)
        response: http.client.HTTPResponse | None = None
        try:
            try:
                connection.request(
                    "GET",
                    self._target(
                        f"extensions/v1/sessions/{urllib.parse.quote(session, safe='')}"
                        f"/runs/{urllib.parse.quote(run, safe='')}/events"
                    ),
                    headers=self._headers(),
                )
                response = connection.getresponse()
            except (TimeoutError, socket.timeout):
                raise HttpControlError("interrupted") from None
            except (OSError, http.client.HTTPException):
                raise HttpControlError("protocol") from None
            if not (200 <= response.status < 300):
                raise _map_status(response.status)

            def chunks() -> Iterator[bytes]:
                assert response is not None
                read1 = getattr(response, "read1", None)
                reader = read1 if callable(read1) else response.read
                while True:
                    try:
                        chunk = reader(4096)
                    except (TimeoutError, socket.timeout):
                        raise HttpControlError("interrupted") from None
                    except (OSError, http.client.HTTPException):
                        raise HttpControlError("protocol") from None
                    if not chunk:
                        return
                    yield chunk

            expected_cursor = 0
            expected_epoch = self._capabilities["epoch"]
            previous_source: int | None = None
            terminal: dict[str, Any] | None = None
            try:
                for value in sse(chunks(), MAX_EVENT_BYTES):
                    try:
                        event = validate_projected_event(value)
                    except SchemaError:
                        raise HttpControlError("protocol") from None
                    source = event.get("source_sequence")
                    if (
                        event.get("epoch") != expected_epoch
                        or event.get("session") != session
                        or event.get("run") != run
                        or event.get("cursor") != expected_cursor
                        or (
                            previous_source is None
                            and (source != 0 or event.get("kind") != "run.started")
                        )
                        or (
                            previous_source is not None
                            and (source <= previous_source or event.get("kind") == "run.started")
                        )
                    ):
                        raise HttpControlError("protocol")
                    if event.get("terminal") is not (event.get("kind") == "run.finished"):
                        raise HttpControlError("protocol")
                    previous_source = source
                    expected_cursor += 1
                    # Callbacks receive an isolated copy; mutating it must not
                    # change lifecycle checks or the returned terminal event.
                    if on_event is not None:
                        on_event(copy.deepcopy(event))
                    if event.get("terminal") is True:
                        terminal = event
                        break
            except HttpControlError:
                raise
            except (TimeoutError, socket.timeout):
                raise HttpControlError("interrupted") from None
            except (OSError, http.client.HTTPException):
                raise HttpControlError("interrupted") from None
            if terminal is None:
                raise HttpControlError("protocol")
            return terminal
        finally:
            if response is not None:
                try:
                    response.close()
                except OSError:
                    pass
            connection.close()


_SSE_DELIMITER_PREFIXES = ("\n", "\n\r", "\r", "\r\n", "\r\n\r")


def _pending_delimiter_bytes(buffer: str) -> int:
    """Trailing framing prefix that is not part of the current event block."""
    for length in range(min(3, len(buffer)), 0, -1):
        if buffer[-length:] in _SSE_DELIMITER_PREFIXES:
            return length
    return 0


def sse(
    chunks: Iterable[bytes],
    max_event_bytes: int = MAX_EVENT_BYTES,
) -> Iterator[Any]:
    """Parse bounded SSE event blocks, rejecting malformed or oversized input."""
    decoder = codecs.getincrementaldecoder("utf-8")("strict")
    buffer = ""
    limit = min(max_event_bytes, MAX_PROTOCOL_FRAME_BYTES)

    for chunk in chunks:
        try:
            text = decoder.decode(chunk, final=False)
        except UnicodeDecodeError:
            raise HttpControlError("protocol") from None
        buffer += text
        while True:
            match = re.search(r"\r?\n\r?\n", buffer)
            if match is None:
                break
            block = buffer[: match.start()]
            buffer = buffer[match.end() :]
            if len(block.encode("utf-8")) > limit:
                raise HttpControlError("limit")
            data = "\n".join(
                line[5:].lstrip()
                for line in re.split(r"\r?\n", block)
                if line.startswith("data:")
            )
            if data:
                try:
                    yield parse_json_strict(data)
                except ValueError:
                    raise HttpControlError("protocol") from None
        if (
            len(buffer.encode("utf-8")) - _pending_delimiter_bytes(buffer)
            > limit
        ):
            raise HttpControlError("limit")
    try:
        decoder.decode(b"", final=True)
    except UnicodeDecodeError:
        raise HttpControlError("protocol") from None
    if buffer.strip():
        raise HttpControlError("protocol")
