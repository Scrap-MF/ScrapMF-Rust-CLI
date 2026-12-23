"""Entry point for ScrapMF's managed gallery-dl environment.

Check responses before extractor-specific retry logic, including requests
with fatal=None. Never print response bodies, credentials or request URLs.
"""
import sys
from urllib.parse import urlsplit
from requests.adapters import HTTPAdapter
from gallery_dl import main

_send = HTTPAdapter.send


def guarded_send(self, request, **kwargs):
    response = _send(self, request, **kwargs)
    code = response.status_code
    delay = response.headers.get("Retry-After", "").strip()
    msg = None
    if code in (401, 403, 429) or (code == 503 and delay):
        msg = f"HTTP Error {code}: site restriction"
    elif response.is_redirect:
        path = urlsplit(response.headers["Location"]).path.lower().rstrip("/")
        if path.startswith(("/challenge/", "/checkpoint/")) or path in ("/challenge", "/checkpoint"):
            msg = "challenge_required: site redirect"
        elif path in ("/accounts/login", "/login", "/login.php", "/i/flow/login"):
            msg = "login_required: site redirect"
    if msg:
        if delay and len(delay) <= 64 and delay.isascii() and delay.isprintable():
            msg += f"; Retry-After: {delay}"
        print(msg, file=sys.stderr, flush=True)
        try:
            response.close()
        finally:
            raise SystemExit(1)
    return response


HTTPAdapter.send = guarded_send
sys.argv[0] = "gallery-dl"
sys.exit(main())
