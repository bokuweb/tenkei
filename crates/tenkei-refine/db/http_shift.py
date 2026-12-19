import json
from contextlib import closing
from functools import partial
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer

from db_replay import verify_schedule
from sqlite_shift import shift


def replay(order, *, guarded):
    with shift(guarded=guarded) as (operations, roster):

        class Handler(BaseHTTPRequestHandler):
            timeout = 3

            def log_message(self, *args):
                pass

            def do_POST(self):
                step = self.path.removeprefix("/")
                if step not in operations:
                    self.send_error(404)
                    return
                result = operations[step]()
                if step.endswith(".read"):
                    status, body = 200, {"allowed": result}
                else:
                    status, body = (200 if result else 409), {"left": bool(result)}
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(json.dumps(body).encode())

        with HTTPServer(("127.0.0.1", 0), Handler) as server:
            server.timeout = 3

            def post(step):
                with closing(
                    HTTPConnection(*server.server_address, timeout=3)
                ) as client:
                    client.request("POST", "/" + step)
                    server.handle_request()
                    with client.getresponse() as response:
                        return {**json.load(response), "status": response.status}

            return verify_schedule(
                order,
                {step: partial(post, step) for step in operations},
                read=roster,
                invariant=lambda event: bool(event.state),
            )
