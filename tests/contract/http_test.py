"""Exercise the compiled binary via a real TCP socket and a throwaway identity."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import selectors
import subprocess
import tempfile
import time
import unittest

PROJECT = "prj_018f7465-04d4-7000-8000-000000000001"
BASE = f"/v1/projects/{PROJECT}"
BOXES = BASE + "/sandboxes"
FIXTURES = Path(__file__).parent / "fixtures/v1"
CREATE = json.loads((FIXTURES / "create.json").read_text())
BINARY = "target/debug/orion-control"


class Lifecycle(unittest.TestCase):
    mode = "development"

    def settings(self):
        return {}

    def launch(self):
        self.server = subprocess.Popen([BINARY,"serve"], env=self.env, text=True,
                                       stdout=subprocess.PIPE, stderr=self.logs)
        with selectors.DefaultSelector() as sel:
            sel.register(self.server.stdout, selectors.EVENT_READ)
            self.assertTrue(sel.select(5), "listener failed to start")
        info=json.loads(self.server.stdout.readline())
        self.assertEqual(info["mode"],self.mode)
        ip,port=info["address"].split(":")
        self.assertEqual(ip,"127.0.0.1")
        self.port=int(port)

    def setUp(self):
        self.token = secrets.token_hex(32)
        self.logs = tempfile.TemporaryFile(mode="w+")
        self.addCleanup(self.logs.close)
        env = {k:v for k,v in os.environ.items() if not k.startswith("ORION__")}
        env.update(ORION__ENVIRONMENT="development",
                   ORION__CONTROL__LISTEN_ADDR="127.0.0.1:0",
                   ORION__CONTROL__TOKEN=self.token,
                   ORION__CONTROL__PROJECT_ID=PROJECT)
        env.update(self.settings())
        self.env = env
        self.launch()
        self.addCleanup(self.shutdown)

    def shutdown(self):
        self.server.terminate()
        try:
            code = self.server.wait(timeout=7)
        except subprocess.TimeoutExpired:
            self.server.kill()
            self.server.wait()
            raise
        finally:
            self.server.stdout.close()
        self.logs.seek(0)
        logs=self.logs.read()
        self.assertNotIn(self.token,logs)
        self.assertNotIn("hidden-input",logs)
        self.assertNotIn("\x1b",logs)
        self.assertEqual(code,0,logs[-500:])
        for line in logs.splitlines():
            fields=json.loads(line)
            self.assertEqual(fields["service"],"orion-control")
            self.assertTrue(fields["trace_id"].startswith("req_"))
            self.assertTrue(fields["version"])

    def call(self,path,method="GET",expect=200,body=None,key=None,etag=None,auth=True,mime="application/json"):
        headers={"Content-Type":mime}
        if auth:
            headers["Authorization"]="Bearer "+self.token
        if key:
            headers["Idempotency-Key"]=key
        if etag:
            headers["If-Match"]=etag
        client=HTTPConnection("127.0.0.1",self.port,timeout=5)
        try:
            payload = body if body is None or isinstance(body, bytes) else json.dumps(body)
            client.request(method,path,body=payload,headers=headers)
            response=client.getresponse()
            data=json.loads(response.read())
            self.assertEqual(response.status,expect,data)
            self.assertTrue(response.headers["X-Orion-Request-ID"].startswith("req_"))
            if expect>=400:
                self.assertEqual(data["error"]["request_id"],response.headers["X-Orion-Request-ID"])
                self.assertNotIn("hidden-input",str(data))
            if expect==202:
                self.assertEqual(response.headers["Location"],BASE+"/operations/"+data["id"])
            return data,response.headers
        finally:
            client.close()

    def wait(self,op,phase):
        for _ in range(100):
            current,_=self.call(BASE+"/operations/"+op["id"])
            if current["state"]=="succeeded":
                break
            self.assertIn(current["state"],["pending","running"])
            time.sleep(0.01)
        else:
            self.fail("operation did not complete")
        obj,h=self.call(BOXES+"/"+op["resource_id"])
        self.assertEqual(obj["status"]["phase"],phase)
        self.assertEqual(obj["metadata"]["generation"],obj["status"]["observed_generation"])
        self.assertNotIn("fence",str(obj))
        return h["ETag"]

    def test_lifecycle(self):
        for probe in ("live","ready"):
            self.call("/health/"+probe,auth=False)
        op,_=self.call(BOXES,"POST",202,CREATE,secrets.token_hex(16))
        tag=self.wait(op,"ready")
        path=BOXES+"/"+op["resource_id"]
        self.assertEqual(self.call(BOXES)[0]["items"][0]["metadata"]["id"],op["resource_id"])
        for suffix,method,phase in [(":hibernate","POST","hibernated"),(":resume","POST","ready"),("","DELETE","deleted")]:
            op,_=self.call(path+suffix,method,202,key=secrets.token_hex(16),etag=tag)
            tag=self.wait(op,phase)
        self.call(path+":resume","POST",409,key=secrets.token_hex(16),etag=tag)

    def test_reject_unsafe_input(self):
        key=secrets.token_hex(16)
        self.call(BOXES,expect=401,auth=False)
        self.call(BOXES.replace(PROJECT,PROJECT[:-1]+("2" if PROJECT[-1]=="1" else "1")),expect=403)
        self.call(BOXES+"?limit=0",expect=400)
        self.call(BOXES+"?limit=101",expect=400)
        self.call(BOXES+"?unknown=true",expect=400)
        self.call(BOXES+"?page_token=fake",expect=400)
        self.call(BOXES,"POST",400,CREATE)
        self.call(BOXES,"POST",400,CREATE,"short")
        self.call(BOXES,"POST",400,dict(CREATE,command="hidden-input"),key)
        self.call(BOXES,"POST",400,dict(CREATE,profile="fake"),key)
        self.call(BOXES,"POST",413,dict(CREATE,extra="x"*16384),key)
        self.call(BOXES,"POST",415,CREATE,key,mime="text/plain")
        for profile in ["flash","light","explore"]:
            self.call(BOXES,"POST",422,dict(CREATE,profile=profile),key)
        self.call(BOXES,"POST",422,dict(CREATE,required_capabilities=["process"]),key)
        self.assertEqual(self.call(BOXES)[0]["items"],[])

    def test_simultaneous_retries_and_optimistic_updates(self):
        key=secrets.token_hex(16)
        def attempt(_):
            return self.call(BOXES,"POST",202,CREATE,key)[0]
        with ThreadPoolExecutor(12) as workers:
            results=list(workers.map(attempt,range(24)))
        self.assertEqual(len({(o["id"],o["resource_id"]) for o in results}),1)
        op=results[0]
        etag=self.wait(op,"ready")
        self.assertEqual(len(self.call(BOXES)[0]["items"]),1)
        self.call(BOXES,"POST",401,CREATE,key,auth=False)
        self.call(BOXES,"POST",409,dict(CREATE,labels={}),key)
        self.assertEqual(self.call(BOXES,"POST",202,dict(reversed(list(CREATE.items()))),key)[0]["id"],op["id"])
        path=BOXES+"/"+op["resource_id"]
        self.call(path,"DELETE",400,key=key)
        self.call(path,"DELETE",412,key=key,etag='"1"')
        delete=self.call(path,"DELETE",202,key=key,etag=etag)[0]
        self.wait(delete,"deleted")
        self.assertEqual(self.call(path,"DELETE",202,key=key,etag=etag)[0]["id"],delete["id"])
        self.assertEqual(attempt(1)["id"],op["id"])

    def test_lost_reply_and_concurrent_update(self):
        # Simulate losing the accepted response before reading its body.
        key = secrets.token_hex(16)
        client = HTTPConnection("127.0.0.1", self.port, timeout=3)
        try:
            client.request("POST", BOXES, body=json.dumps(CREATE),
                           headers={"Authorization":"Bearer "+self.token,
                                    "Content-Type":"application/json",
                                    "Idempotency-Key":key})
            response = client.getresponse()
            self.assertEqual(response.status,202)
            path = response.headers["Location"]
            response.close()
        finally:
            client.close()
        op, _ = self.call(BOXES,"POST",202,CREATE,key)
        self.assertEqual(path, BASE+"/operations/"+op["id"])
        etag = self.wait(op,"ready")
        self.assertEqual(len(self.call(BOXES)[0]["items"]),1)
        route = BOXES+"/"+op["resource_id"]+":hibernate"

        def change(_):
            conn = HTTPConnection("127.0.0.1",self.port,timeout=3)
            try:
                conn.request("POST",route,headers={"Authorization":"Bearer "+self.token,
                                                  "If-Match":etag,
                                                  "Idempotency-Key":secrets.token_hex(16)})
                reply = conn.getresponse()
                return reply.status,json.loads(reply.read())
            finally:
                conn.close()
        with ThreadPoolExecutor(2) as workers:
            updates = list(workers.map(change,range(2)))
        self.assertEqual(sorted(status for status,_ in updates),[202,412])
        self.wait(next(o for status,o in updates if status==202),"hibernated")

    def test_pagination(self):
        def create():
            return self.call(BOXES,"POST",202,CREATE,secrets.token_hex(16))[0]["resource_id"]
        a,b=create(),create()
        page,_=self.call(BOXES+"?limit=1")
        self.assertEqual(page["items"][0]["metadata"]["id"],a)
        create()
        rest,_=self.call(BOXES+"?limit=1&page_token="+page["next_page_token"])
        self.assertEqual(rest["items"][0]["metadata"]["id"],b)
        self.assertIsNone(rest["next_page_token"])


if __name__=="__main__":
    unittest.main(verbosity=2)
