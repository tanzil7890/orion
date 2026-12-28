"""Create, poll, hibernate, resume and delete using the loopback development API."""
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import time

project = os.environ["ORION__CONTROL__PROJECT_ID"]
token = os.environ["ORION__CONTROL__TOKEN"]
host, port = os.environ["ORION__CONTROL__LISTEN_ADDR"].split(":")
if host != "127.0.0.1":
    raise SystemExit("The example requires 127.0.0.1")
collection = f"/v1/projects/{project}/sandboxes"

def call(path, method="GET", payload=None, tag=None):
    headers = {"Authorization": "Bearer " + token}
    if method != "GET":
        headers["Idempotency-Key"] = secrets.token_hex(16)
    if payload:
        headers["Content-Type"] = "application/json"
    if tag:
        headers["If-Match"] = tag
    connection = HTTPConnection(host, int(port), timeout=3)
    try:
        connection.request(method, path, body=payload, headers=headers)
        response = connection.getresponse()
        data = json.loads(response.read())
        if response.status >= 400:
            raise RuntimeError(data["error"]["code"])
        return data, response.headers
    finally:
        connection.close()

def wait(operation):
    for _ in range(100):
        op, _ = call(f"/v1/projects/{project}/operations/" + operation["id"])
        if op["state"] == "succeeded":
            return
        if op["state"] in {"failed","cancelled"}:
            raise RuntimeError(op["error"] or "cancelled")
        time.sleep(0.02)
    raise TimeoutError("Operation still pending")

for _ in range(50):
    try:
        call("/health/ready")
        break
    except ConnectionRefusedError:
        time.sleep(0.02)
else:
    raise TimeoutError("Local service did not start")

body = Path("tests/contract/fixtures/v1/create.json").read_bytes()
operation, _ = call(collection, "POST", body)
path = collection + "/" + operation["resource_id"]
for suffix, method in [(":hibernate","POST"), (":resume","POST"), ("","DELETE"), (None,None)]:
    wait(operation)
    sandbox, response = call(path)
    print(sandbox["metadata"]["id"], sandbox["status"]["phase"])
    if suffix is not None:
        operation, _ = call(path + suffix, method, tag=response["ETag"])
