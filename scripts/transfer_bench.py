"""Measure MacDrop HTTP uploads on a trusted LAN. Python 3.9+, standard library."""
import argparse
import getpass
import hashlib
import http.client
import json
import os
from pathlib import Path
import time
from urllib.parse import quote


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def upload(path, host, port, device):
    token = getpass.getpass("Peer auth token: " if device else "Web Drop token: ")
    headers = {"X-Filename": quote(path.name)}
    if device:
        headers.update({"X-Device-Id": device, "X-Auth-Token": token})
    else:
        headers["X-Mobile-Token"] = token

    connection = http.client.HTTPConnection(host, port, timeout=300, blocksize=262144)
    try:
        with path.open("rb") as source:
            size = os.fstat(source.fileno()).st_size
            headers["Content-Length"] = str(size)
            start = time.perf_counter()
            endpoint = "/api/upload" if device else "/api/mobile/upload"
            connection.request("POST", endpoint, source, headers)
            response = connection.getresponse()
            if response.status != 200:
                raise SystemExit(f"HTTP {response.status}")
            result = json.loads(response.read(65536))
            elapsed = time.perf_counter() - start
            if not result.get("success") or result.get("bytesReceived", size) != size:
                raise SystemExit("Upload failed or size mismatch")
            print(f"Saved as {result['filename']}")
            print(f"{size} bytes in {elapsed:.3f} s, {size / elapsed / 1e6:.2f} MB/s")
    finally:
        connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--send", metavar="HOST", help="Receiver IP address")
    group.add_argument("--verify", metavar="SHA256", help="Compare a received file")
    parser.add_argument("--port", type=int, default=52520)
    parser.add_argument("--device", help="Paired sender ID for /api/upload instead of Web Drop")
    args = parser.parse_args()
    if args.send:
        upload(args.file, args.send, args.port, args.device)
    actual = digest(args.file)
    print("SHA-256", actual)
    if args.verify is not None:
        if actual != args.verify.lower():
            raise SystemExit("SHA-256 mismatch")
        print("SHA-256 OK")


if __name__ == "__main__":
    main()
