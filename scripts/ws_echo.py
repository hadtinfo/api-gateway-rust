"""Minimal WebSocket echo check: ws_echo.py <host> <port> <path> <message>. Exit 0 if echoed."""
import base64, os, socket, struct, sys

host, port, path, msg = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4].encode()
s = socket.create_connection((host, port), timeout=10)
key = base64.b64encode(os.urandom(16)).decode()
s.sendall((f"GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
           f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
resp = b""
while b"\r\n\r\n" not in resp:
    chunk = s.recv(4096)
    if not chunk:
        sys.exit("connection closed during handshake")
    resp += chunk
head, rest = resp.split(b"\r\n\r\n", 1)
if b" 101 " not in head.split(b"\r\n")[0]:
    sys.exit("handshake failed: " + head.split(b"\r\n")[0].decode())
mask = os.urandom(4)
s.sendall(bytes([0x81, 0x80 | len(msg)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(msg)))
buf = rest
while len(buf) < 2 or len(buf) < 2 + (buf[1] & 0x7F):
    chunk = s.recv(4096)
    if not chunk:
        sys.exit("connection closed before echo")
    buf += chunk
n = buf[1] & 0x7F
got = buf[2:2 + n]
if got != msg:
    sys.exit(f"echo mismatch: {got!r}")
print(f"echo ok: {got.decode()}")
