"""Forward Director HTTP and drop a transfer reply after the upstream commit.

The channel sees a lost response. The Director has already finished move_lease
because this proxy reads the upstream response before it discards it.
Heartbeats and every other request are forwarded. Drops start only after the
arm file exists, so warm-up is not the dropped call.
"""

import os
import socket
import sys
import threading


def read_message(sock):
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = sock.recv(4096)
        if not chunk:
            return data
        data += chunk
    head, _, rest = data.partition(b"\r\n\r\n")
    length = 0
    for line in head.split(b"\r\n")[1:]:
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip() or b"0")
    while len(rest) < length:
        chunk = sock.recv(4096)
        if not chunk:
            break
        rest += chunk
    return head + b"\r\n\r\n" + rest[:length]


def main():
    if len(sys.argv) != 7:
        print(
            "usage: h1_director_drop.py LISTEN_HOST LISTEN_PORT UPSTREAM_HOST UPSTREAM_PORT DROPS ARM_FILE",
            file=sys.stderr,
        )
        return 2
    listen_host, listen_port, upstream_host, upstream_port, drops, arm = sys.argv[1:]
    remaining = int(drops)
    lock = threading.Lock()
    server = socket.socket()
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind((listen_host, int(listen_port)))
    server.listen(32)
    print("h1 director drop listening", flush=True)

    def handle(client):
        nonlocal remaining
        try:
            request = read_message(client)
            if not request:
                return
            first = request.split(b"\r\n", 1)[0]
            drop = False
            with lock:
                if (
                    remaining > 0
                    and first.startswith(b"POST /v1/transfer ")
                    and os.path.exists(arm)
                ):
                    remaining -= 1
                    drop = True
            upstream = socket.create_connection((upstream_host, int(upstream_port)), 5)
            upstream.sendall(request)
            response = read_message(upstream)
            upstream.close()
            if drop:
                print("dropped one transfer reply after the upstream response", flush=True)
                return
            if response:
                client.sendall(response)
        except OSError as err:
            print("director drop proxy error: {}".format(err), flush=True)
        finally:
            client.close()

    while True:
        client, _addr = server.accept()
        threading.Thread(target=handle, args=(client,), daemon=True).start()


if __name__ == "__main__":
    sys.exit(main() or 0)
