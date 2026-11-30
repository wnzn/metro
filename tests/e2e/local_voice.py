#!/usr/bin/env python3
"""Exercise device voice through real Metro binaries and a loopback audio endpoint."""

from contextlib import ExitStack
from email import policy
from email.parser import BytesParser
from functools import partial
from http.server import BaseHTTPRequestHandler, HTTPServer
import base64
import http.client
import io
import json
from pathlib import Path
import secrets
import signal
import sys
import threading
import time
from urllib.parse import urlencode
import wave

from device_connector import (
    assert_hidden, issue_token, private_file, start_connector, start_server_with_log_guard,
    wait_exit, wait_online,
)
from smoke import (
    HOST, MAX_BODY, SPACES, check_processes, clean_env, create_space, main, remaining, request,
    require, server_port, stop_child, temp_state, terminate, wait_for_server,
)

MODELS = {"transcription": "local-whisper-fixture", "speech": "local-tts-fixture"}
PROVIDERS = "/v1/providers"
SETTINGS = "/v1/voice/settings"
MIB = 1024 * 1024


class AudioHandler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, data, mime="application/json"):
        if mime == "application/json":
            data = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        vendor = self.server
        require(self.path == "/v1/models", "unexpected audio fixture listing path")
        auth = self.headers.get("Authorization")
        if auth is None:
            # The keyless TTS endpoint doesn't implement model discovery.
            vendor.calls.append("unlisted")
            self.reply(404, {"error": {"message": "model listing not implemented"}})
        else:
            require(auth == f"Bearer {vendor.key}", "wrong credential on model listing")
            vendor.calls.append("models")
            self.reply(200, {"data": [{"id": MODELS["transcription"]}]})

    def do_POST(self):
        vendor = self.server
        auth = self.headers.get("Authorization")
        size = int(self.headers.get("Content-Length", "0"))
        require(0 < size <= len(vendor.wav) + 4096, "unexpected audio provider request size")
        data = self.rfile.read(size)
        if self.path == "/v1/audio/transcriptions":
            require(auth == f"Bearer {vendor.key}", "transcription did not use the local key")
            content_type = self.headers.get("Content-Type", "")
            fields = BytesParser(policy=policy.default).parsebytes(
                f"Content-Type: {content_type}\r\n\r\n".encode() + data
            )
            require(fields.get_content_type() == "multipart/form-data" and fields.is_multipart(),
                    "transcription did not send multipart form data")
            parts = {part.get_param("name", header="content-disposition"): part
                     for part in fields.iter_parts()}
            require(set(parts) == {"model", "file", "response_format"},
                    "unexpected transcription form fields")
            require(parts["model"].get_payload(decode=True) == MODELS["transcription"].encode()
                    and parts["response_format"].get_payload(decode=True) == b"json",
                    "wrong transcription model or response format")
            file = parts["file"]
            require(file.get_filename() == "recording.wav"
                    and file.get_content_type() == "audio/wav"
                    and file.get_payload(decode=True) == vendor.wav,
                    "transcription did not forward the original WAV")
            vendor.calls.append("transcription")
            self.reply(200, {"text": f"  {vendor.transcript}  "})
        else:
            require(self.path == "/v1/audio/speech", "unexpected audio fixture request path")
            require(auth is None, "keyless speech endpoint received an Authorization header")
            require(self.headers.get_content_type() == "application/json"
                    and json.loads(data) == {
                        "model": MODELS["speech"], "input": vendor.spoken,
                        "voice": "nova", "response_format": "mp3",
                    }, "wrong speech model, text, voice or response format")
            vendor.calls.append("speech")
            self.reply(200, vendor.mp3, "audio/mpeg")


class AudioFixture(HTTPServer):
    def __init__(self):
        super().__init__((HOST, 0), AudioHandler)
        self.base_url = f"http://{HOST}:{self.server_port}/v1"
        self.key = f"local-voice-test-{secrets.token_hex(24)}"
        self.spoken = f"Speak this voice fixture sentence {secrets.token_hex(12)}"
        self.transcript = f"Transcribed voice fixture {secrets.token_hex(12)}"
        self.wav_marker = secrets.token_hex(24).encode()
        self.mp3_marker = secrets.token_hex(24).encode()
        wav = io.BytesIO()
        with wave.open(wav, "wb") as writer:
            writer.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
            writer.writeframes((self.wav_marker + bytes(1024 - len(self.wav_marker))) * 4100)
        self.wav = wav.getvalue()
        # Synthetic MPEG-1 Layer III frames (128 kbit/s, 44.1 kHz), with a
        # distinctive marker in the first frame's ancillary data.
        header = bytes.fromhex("ff fb 90 64")
        frame = header + bytes(417 - len(header))
        self.mp3 = frame[:-len(self.mp3_marker)] + self.mp3_marker + frame * 5199
        self.calls = []
        self.error = None

    def get_request(self):
        conn, addr = super().get_request()
        conn.settimeout(5)
        return conn, addr

    def handle_error(self, _request, _address):
        # Never echo fixture request/response content or HTTP headers.
        if self.error is not None:
            return
        error = sys.exc_info()[1]
        self.error = str(error) if type(error) is RuntimeError else "audio fixture handler failed"


def voice_request(port, deadline, token, capability, vendor, *, space=None, status=200):
    if capability == "transcription":
        path = "/v1/voice/transcribe"
        if space is not None:
            path += "?" + urlencode({"space_id": space})
        mime, data = "audio/wav", vendor.wav
    else:
        path = "/v1/voice/speech"
        body = {"text": vendor.spoken}
        if space is not None:
            body["space_id"] = space
        mime, data = "application/json", json.dumps(body).encode()

    conn = http.client.HTTPConnection(HOST, port, timeout=remaining(deadline))
    try:
        conn.connect()
        sock = conn.sock
        conn.request("POST", path, data, {
            "Authorization": f"Bearer {token}",
            "Content-Type": mime,
        })
        sock.settimeout(remaining(deadline))
        with conn.getresponse() as response:
            require(vendor.error is None, vendor.error)
            require(response.status == status,
                    f"{path}: expected HTTP {status}, got HTTP {response.status}")
            is_mp3 = capability == "speech" and status == 200
            limit = len(vendor.mp3) if is_mp3 else MAX_BODY
            received = bytearray()
            while True:
                sock.settimeout(remaining(deadline))
                chunk = response.read1(65536)
                if not chunk:
                    break
                received.extend(chunk)
                require(len(received) <= limit, f"{path}: oversized response")
            if is_mp3:
                require(response.getheader("Content-Type") == "audio/mpeg"
                        and response.getheader("Cache-Control") == "no-store"
                        and received == vendor.mp3, "Metro did not return the original uncached MP3")
                return None
            decoded = json.loads(received)
            if status == 200:
                require(decoded == {"text": vendor.transcript}, "incorrect transcription response")
            return decoded
    finally:
        conn.close()


def assert_not_persisted(db, vendor, private):
    require(db.is_file() and db.stat().st_size > 0, "Metro did not create a SQLite database")
    markers = [value.encode() for value in (*private, vendor.spoken, vendor.transcript)]
    for marker in (vendor.wav_marker, vendor.mp3_marker):
        markers.append(marker)
        # Match the interior of the marker even at an arbitrary base64 alignment.
        markers.extend(base64.b64encode(marker[offset:offset + 42]) for offset in range(3))
    for path in (db, Path(f"{db}-wal"), Path(f"{db}-journal")):
        if path.is_file():
            data = path.read_bytes()
            require(not any(marker in data for marker in markers),
                    "private voice settings or payload found in Metro SQLite")


def local_voice(server_binary, connector, timeout):
    alice, bob = (secrets.token_hex(24) for _ in range(2))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        env = clean_env(directory)
        deadline = time.monotonic() + timeout
        vendor = stack.enter_context(AudioFixture())
        require(len(vendor.wav) > 4 * MIB and len(base64.b64encode(vendor.mp3)) > 2 * MIB,
                "fixture payloads must exceed legacy relay limits")
        thread = threading.Thread(target=vendor.serve_forever, kwargs={"poll_interval": 0.05})
        thread.start()
        stack.callback(thread.join, 3)
        stack.callback(vendor.shutdown)
        port, db = server_port(), state / "metro.sqlite"
        server = start_server_with_log_guard(stack, server_binary, state, env | {
            "METRO_BIND": f"{HOST}:{port}",
            "METRO_DB": str(db),
            "METRO_DEV_USERS": json.dumps({"alice": alice, "bob": bob}),
        }, vendor.key)
        wait_for_server(port, [server], vendor, deadline)
        call = partial(request, port, deadline)
        voice = partial(voice_request, port, deadline, vendor=vendor)
        home = state / "connector-home"
        home.mkdir(mode=0o700)
        connector_env = env | {"METRO_CONNECTOR_HOME": str(home), "METRO_CONNECTOR_POLL_MS": "50"}
        key_file = state / "vendor-key"
        private_file(key_file, vendor.key)
        catalog = {entry["id"]: entry for entry in
                   call(alice, "GET", "/v1/provider-catalog", read_json=True)["providers"]}
        paths, choices, children = {}, {}, [server]
        private = [vendor.key, vendor.base_url]
        for capability, model in MODELS.items():
            kind = f"device-{capability}"
            entry = catalog.get(kind, {})
            require(entry.get("capability") == capability and entry.get("execution") == "device",
                    f"missing or incorrect catalog entry for {kind}")
            created = call(alice, "POST", PROVIDERS, body={
                "name": f"Device {capability}", "provider_id": kind, "model": model,
            }, expect=(201,), read_json=True)
            require(created["capability"] == capability and created["execution"] == "device"
                    and created["model"] == model and created["is_default"]
                    and created["has_key"] is False and "base_url" not in created,
                    f"incorrect metadata for {kind}")
            connection = created["id"]
            choices[f"{capability}_connection_id"] = connection
            path = paths[capability] = f"{PROVIDERS}/{connection}"
            status_path = f"{path}/device-token"
            token = issue_token(call, alice, status_path)
            private.append(token)
            error = voice(alice, capability, status=503)
            require("offline" in error["error"].lower(), f"{kind} did not report its offline device")
            token_file = state / f"{capability}-token"
            private_file(token_file, token)
            args = (["--api-key-file", str(key_file)] if capability == "transcription"
                    else ["--no-api-key"])
            setup = start_connector(stack, connector, state, connector_env, [
                "setup", "--profile", capability, "--server-url", f"http://{HOST}:{port}",
                "--kind", kind, "--base-url", vendor.base_url, "--device-token-file",
                str(token_file), "--model", model, "--yes", *args,
            ])
            wait_exit(setup, deadline, 0, f"{kind} setup")
            token_file.unlink()
            worker = start_connector(
                stack, connector, state, connector_env, ["run", "--profile", capability],
            )
            children.append((worker, f"{kind} connector"))
            assert_hidden(wait_online(call, alice, status_path, children, vendor, deadline), private)
        key_file.unlink()
        require(not vendor.calls, "setup or the offline probes contacted the audio endpoint")

        listing = call(alice, "POST", f"{paths['transcription']}/models", body={}, read_json=True)
        require(listing["models"] == [MODELS["transcription"]],
                "model listing did not reach the transcription endpoint")
        call(alice, "POST", f"{paths['speech']}/models", body={}, expect=(502,),
             label="speech endpoint does not implement listing")
        owned = call(alice, "PUT", SETTINGS, body={"voice": "nova"}, read_json=True)
        for capability, model in MODELS.items():
            choice = owned[capability]
            require(choice["connection_id"] is None and choice["effective"]["owned"] is True
                    and choice["effective"]["model"] == model,
                    f"device {capability} is not the effective default")
            voice(alice, capability)

        space = create_space(call, alice, "Voice fixtures")
        members = f"{SPACES}/{space}/members"
        call(alice, "POST", members, body={"user_id": "bob"})
        call(bob, "PUT", SETTINGS, body=choices, expect=(422,), label="private voice choices")
        for path in paths.values():
            call(alice, "PUT", f"{path}/sharing", body={
                "visibility": "spaces", "space_ids": [space],
            })
            call(bob, "GET", f"{path}/device-token", expect=(404,),
                 label="borrower cannot manage pairing")
        borrowed = call(bob, "PUT", SETTINGS, body=choices | {"voice": "nova"}, read_json=True)
        for capability, model in MODELS.items():
            effective = borrowed[capability]["effective"]
            require(effective["owned"] is False and effective["model"] == model
                    and effective["connection_id"] == choices[f"{capability}_connection_id"],
                    f"missing borrowed {capability} metadata")
            voice(bob, capability, space=space)
            denied = voice(bob, capability, status=409)
            require(denied["code"] == "voice_not_set_up", "Space share usable outside its Space")
        assert_hidden((owned, borrowed, call(alice, "GET", PROVIDERS, read_json=True)), private)
        call(alice, "DELETE", members, body={"user_id": "bob"})
        for capability in MODELS:
            voice(bob, capability, space=space, status=404)

        check_processes(children, vendor)
        require(vendor.calls == [
            "models", "unlisted", "transcription", "speech", "transcription", "speech",
        ], "unexpected traffic reached the audio endpoint")
        assert_not_persisted(db, vendor, private)
        stop_child(server[0])
        assert_not_persisted(db, vendor, private)
    print("PASS: large device voice payloads, local credentials, optional listing, "
          "offline failure, scoped sharing and no voice payload persistence.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    raise SystemExit(main(local_voice, binaries=("metro-server", "metro-connector"),
                          description=__doc__))
