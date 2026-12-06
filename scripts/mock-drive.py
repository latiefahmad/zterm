#!/usr/bin/env python3
"""Server Google Drive tiruan untuk tes Tim dan riwayat chat (tanpa akun Google).

Token = "tok-<email>". Aturan meniru scope drive.file: pemilik selalu bisa membuka filenya;
akun lain butuh izin (permission) DAN sudah "memilih" file lewat Picker (POST /pick).

    python3 scripts/mock-drive.py 127.0.0.1 8790
    curl -X POST 'http://127.0.0.1:8790/pick?email=budi@x.com&file=<id>'
"""
import json
import re
import sys
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

FILES = {}   # id -> {name, mime, owner, data, perms: {pid: {email, role}}, trashed, props, parents}
SESSIONS = {}  # id -> {meta, data, owner, update}
PICKED = set()  # (email, file_id)
FAULTS = []  # antrean gangguan untuk tes retry: {method, path, status, count, retry_after, message}


def take_fault(method, path):
    for fault in list(FAULTS):
        if fault["count"] > 0 and method == fault["method"] and path.startswith(fault["path"]):
            fault["count"] -= 1
            if fault["count"] == 0:
                FAULTS.remove(fault)
            return fault
    return None


def now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def can_open(email, f, fid):
    if f["trashed"]:
        return False
    if f["owner"] == email:
        return True
    shared = any(p["email"] == email for p in f["perms"].values())
    return shared and (email, fid) in PICKED


def file_json(fid, f):
    return {
        "id": fid,
        "name": f["name"],
        "mimeType": f.get("mime"),
        "size": str(len(f.get("data", b""))),
        "createdTime": f.get("created", now()),
        "modifiedTime": f.get("modified", now()),
        "appProperties": f.get("props", {}),
        "parents": f.get("parents", []),
        "owners": [{"emailAddress": f["owner"]}],
    }


def matches(f, q):
    mime = re.search(r"mimeType = '([^']+)'", q)
    if mime and f.get("mime") != mime.group(1):
        return False
    name = re.search(r"name = '([^']+)'", q)
    if name and f.get("name") != name.group(1):
        return False
    for key, value in re.findall(r"appProperties has \{ key='([^']+)' and value='([^']+)' \}", q):
        if f.get("props", {}).get(key) != value:
            return False
    return True


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, code, body=b"", ctype="application/json", headers=None):
        if isinstance(body, (dict, list)):
            body = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def err(self, code, msg):
        self.reply(code, {"error": {"code": code, "message": msg}})

    def who(self):
        a = self.headers.get("Authorization", "")
        return a[len("Bearer tok-"):] if a.startswith("Bearer tok-") else None

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def base_url(self):
        host = self.headers.get("Host") or "127.0.0.1"
        return f"http://{host}"

    def create_file(self, email, meta, data):
        fid = uuid.uuid4().hex[:16]
        FILES[fid] = {
            "name": meta.get("name", fid),
            "mime": meta.get("mimeType"),
            "owner": email,
            "data": data,
            "perms": {},
            "trashed": False,
            "props": meta.get("appProperties", {}),
            "parents": meta.get("parents", []),
            "created": now(),
            "modified": now(),
        }
        return fid

    def handle_any(self, method):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        path = u.path
        if method == "POST" and path == "/pick":
            PICKED.add((q["email"], q["file"]))
            return self.reply(200, {"ok": True})
        if method == "GET" and path == "/debug":
            return self.reply(200, {k: {**v, "data": v["data"].decode("utf-8", "replace")} for k, v in FILES.items()})
        if method == "POST" and path == "/fault":
            FAULTS.append({
                "method": q.get("method", "GET"),
                "path": q.get("path", "/"),
                "status": int(q.get("status", "500")),
                "count": int(q.get("count", "1")),
                "retry_after": q.get("retry_after"),
                "message": q.get("message", "injected fault"),
            })
            return self.reply(200, {"ok": True})
        email = self.who()
        if not email:
            return self.err(401, "Invalid Credentials")

        fault = take_fault(method, path)
        if fault:
            headers = {}
            if fault["retry_after"] is not None:
                headers["Retry-After"] = fault["retry_after"]
            return self.reply(
                fault["status"],
                {"error": {"code": fault["status"], "message": fault["message"]}},
                headers=headers,
            )

        # ---- Resumable upload: mulai sesi ----
        if method == "POST" and path == "/upload/drive/v3/files" and q.get("uploadType") == "resumable":
            meta = json.loads(self.body() or b"{}")
            sid = uuid.uuid4().hex
            SESSIONS[sid] = {"meta": meta, "data": b"", "owner": email, "update": None}
            return self.reply(200, {}, headers={"Location": f"{self.base_url()}/upload/session/{sid}"})

        # ---- Resumable update: mulai sesi ----
        m = re.fullmatch(r"/upload/drive/v3/files/(\w+)", path)
        if method == "PATCH" and m and q.get("uploadType") == "resumable":
            fid = m.group(1)
            f = FILES.get(fid)
            if not f or not can_open(email, f, fid):
                return self.err(404, "File not found")
            sid = uuid.uuid4().hex
            SESSIONS[sid] = {"meta": {"name": f["name"], "appProperties": f.get("props", {})},
                             "data": b"", "owner": email, "update": fid}
            return self.reply(200, {}, headers={"Location": f"{self.base_url()}/upload/session/{sid}"})

        # ---- Isi chunk resumable ----
        m = re.fullmatch(r"/upload/session/(\w+)", path)
        if method == "PUT" and m:
            s = SESSIONS.get(m.group(1))
            if not s:
                return self.err(404, "Upload session not found")
            chunk = self.body()
            cr = self.headers.get("Content-Range", "")
            mm = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", cr)
            if mm:
                start, end, total = (int(x) for x in mm.groups())
                if start != len(s["data"]):
                    return self.err(400, "Upload offset mismatch")
                s["data"] += chunk
                if end + 1 >= total:
                    if s["update"]:
                        f = FILES.get(s["update"])
                        if not f:
                            return self.err(404, "File not found")
                        f["data"] = s["data"]
                        f["modified"] = now()
                        fid = s["update"]
                    else:
                        fid = self.create_file(s["owner"], s["meta"], s["data"])
                    SESSIONS.pop(m.group(1), None)
                    return self.reply(200, {"id": fid})
                return self.reply(308, b"", headers={"Range": f"bytes=0-{len(s['data']) - 1}"})
            return self.err(400, "Content-Range tidak valid")

        # ---- Multipart / JSON create ----
        if method == "POST" and path == "/upload/drive/v3/files":
            raw = self.body()
            ctype = self.headers.get("Content-Type", "")
            if "multipart" not in ctype:
                meta = json.loads(raw or b"{}")
                return self.reply(200, {"id": self.create_file(email, meta, b"")})
            boundary = re.search(r"boundary=(\S+)", ctype).group(1).encode()
            parts = [p for p in raw.split(b"--" + boundary) if p.strip() not in (b"", b"--")]
            meta = json.loads(parts[0].split(b"\r\n\r\n", 1)[1].strip())
            data = parts[1].split(b"\r\n\r\n", 1)[1]
            data = data[:-2] if data.endswith(b"\r\n") else data
            return self.reply(200, {"id": self.create_file(email, meta, data)})

        # ---- PATCH uploadType=media (isi file lama) ----
        m = re.fullmatch(r"/upload/drive/v3/files/(\w+)", path)
        if method == "PATCH" and m:
            f = FILES.get(m.group(1))
            if not f or not can_open(email, f, m.group(1)):
                return self.err(404, "File not found")
            f["data"] = self.body()
            f["modified"] = now()
            return self.reply(200, {"id": m.group(1)})

        # ---- Buat folder / file metadata (JSON) ----
        if method == "POST" and path == "/drive/v3/files":
            meta = json.loads(self.body() or b"{}")
            return self.reply(200, {"id": self.create_file(email, meta, b"")})

        # ---- Daftar file ----
        if method == "GET" and path == "/drive/v3/files":
            query = q.get("q", "")
            out = [file_json(fid, f) for fid, f in FILES.items() if can_open(email, f, fid) and matches(f, query)]
            if q.get("orderBy", "").startswith("createdTime"):
                out.sort(key=lambda x: x["createdTime"])
            return self.reply(200, {"files": out})

        # ---- Satu file ----
        m = re.fullmatch(r"/drive/v3/files/(\w+)", path)
        if m:
            fid = m.group(1)
            f = FILES.get(fid)
            if not f or not can_open(email, f, fid):
                return self.err(404, "File not found")
            if method == "GET" and q.get("alt") == "media":
                return self.reply(200, f["data"], "application/octet-stream")
            if method == "GET":
                return self.reply(200, file_json(fid, f))
            if method == "PATCH":
                if f["owner"] != email:
                    return self.err(403, "The user does not have sufficient permissions for this file.")
                patch = json.loads(self.body() or b"{}")
                if "trashed" in patch:
                    f["trashed"] = bool(patch["trashed"])
                if "name" in patch:
                    f["name"] = patch["name"]
                if "appProperties" in patch:
                    f["props"] = patch["appProperties"]
                f["modified"] = now()
                return self.reply(200, {"id": fid})
            if method == "DELETE":
                FILES.pop(fid, None)
                return self.reply(204)

        # ---- Izin berbagi (fitur Tim) ----
        m = re.fullmatch(r"/drive/v3/files/(\w+)/permissions(?:/(\w+))?", path)
        if m:
            fid, pid = m.groups()
            f = FILES.get(fid)
            if not f or not can_open(email, f, fid):
                return self.err(404, "File not found")
            if method == "POST":
                if f["owner"] != email:
                    return self.err(403, "The user does not have sufficient permissions for this file.")
                b = json.loads(self.body())
                new = uuid.uuid4().hex[:8]
                f["perms"][new] = {"email": b["emailAddress"].lower(), "role": b["role"], "message": q.get("emailMessage")}
                return self.reply(200, {"id": new})
            if method == "GET":
                perms = [{"id": "owner", "emailAddress": f["owner"], "role": "owner"}] + \
                        [{"id": k, "emailAddress": v["email"], "role": v["role"]} for k, v in f["perms"].items()]
                return self.reply(200, {"permissions": perms})
            if method == "DELETE":
                p = f["perms"].get(pid)
                if not p:
                    return self.err(404, "Permission not found")
                if f["owner"] != email and p["email"] != email:
                    return self.err(403, "The user does not have sufficient permissions for this file.")
                del f["perms"][pid]
                return self.reply(204)
        return self.err(404, "Not found: " + method + " " + path)

    def do_GET(self): self.handle_any("GET")
    def do_POST(self): self.handle_any("POST")
    def do_PATCH(self): self.handle_any("PATCH")
    def do_DELETE(self): self.handle_any("DELETE")
    def do_PUT(self): self.handle_any("PUT")


if __name__ == "__main__":
    host, port = (sys.argv[1], int(sys.argv[2])) if len(sys.argv) > 2 else ("127.0.0.1", 8790)
    print(f"mock drive on {host}:{port}", flush=True)
    ThreadingHTTPServer((host, port), H).serve_forever()
