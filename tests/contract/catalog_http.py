"""Exercise the private catalog with a preverified build, then restart to revoke."""
import json
import os
import secrets
import sys
import unittest

import http_test as http
from postgres_http_test import Durable


class Catalog(Durable):
    def settings(self):
        self.public = os.environ["ORION_TEST_CATALOG_PUBLIC"]
        self.envelope = bytes.fromhex(os.environ["ORION_TEST_CATALOG_ENVELOPE"])
        self.image = http.BASE + "/images"
        self.templates = http.BASE + "/templates"
        return dict(super().settings(), ORION__CONTROL__CATALOG_KEY=self.public)

    def test_publish(self):
        key = secrets.token_hex(16)
        build = self.image + ":build"
        self.call(build, "POST", 401, self.envelope, key, auth=False)
        self.call(build, "POST", 400, self.envelope)
        self.call(build, "POST", 400, self.envelope+b" ", key)
        self.call(build, "POST", 413, bytes(16385), key)
        self.call(build, "POST", 415, self.envelope, key, mime="text/plain")
        self.call(build, "POST", 400, dict(command="hidden-input"), key)
        self.call(self.image.replace(http.PROJECT, "prj_018f7465-04d4-7000-8000-000000000099"), expect=403)
        signature = json.loads(self.envelope)["signature"].encode()
        invalid = self.envelope.replace(signature, b"0"*len(signature))
        self.call(build, "POST", 403, invalid, key)
        self.assertEqual(self.call(self.image)[0]["items"], [])
        item, _ = self.call(build, "POST", 200, self.envelope, key)
        self.assertEqual(item["state"], "built")
        revision = item["revision"]
        self.assertRegex(revision, "^sha256:[0-9a-f]{64}$")
        self.assertEqual(self.call(build, "POST", 200, self.envelope, key)[0], item)
        self.call(build, "POST", 409, invalid, key)
        self.call(self.templates+"/"+revision, expect=404)
        self.assertEqual(self.call(self.image+"/"+item["image_id"])[0]["revisions"], [item])
        self.assertEqual(len(self.call(self.image)[0]["items"]), 1)
        draft = dict(revision=revision)
        self.call(self.templates, "POST", 400, dict(draft, command="hidden-input"), key)
        result, response = self.call(self.templates, "POST", 200, draft, key)
        self.assertEqual(result["state"], "draft")
        path = self.templates + "/" + revision
        tag = response["ETag"]
        self.call(path+":publish", "POST", 409, key=key, etag=tag)
        self.call(path+":test", "POST", 400, key=key)
        testing, response = self.call(path+":test", "POST", key=key, etag=tag)
        self.assertEqual(testing["state"], "testing")
        self.call(path+":publish", "POST", 412, key=key, etag=tag)
        tag = response["ETag"]
        self.crash()
        # A changed verification key prevents publication after restart.
        self.env["ORION__CONTROL__CATALOG_KEY"] = "21"*32
        self.launch()
        self.call(path+":publish", "POST", 403, key=key, etag=tag)
        self.crash()
        self.env["ORION__CONTROL__CATALOG_KEY"] = self.public
        self.launch()
        published, _ = self.call(path+":publish", "POST", key=key, etag=tag)
        self.assertEqual(published["state"], "published")
        self.assertEqual(self.call(path+":publish", "POST", key=key, etag=tag)[0], published)
        self.assertEqual(self.call(self.templates)[0]["items"], [published])
        self.assertNotIn(signature.decode(), str(published))

    def test_revoke(self):
        item, = self.call(self.templates)[0]["items"]
        self.assertEqual(item["state"], "published")
        path = self.templates + "/" + item["revision"]
        tag = self.call(path)[1]["ETag"]
        key = secrets.token_hex(16)
        revoked, response = self.call(path+":revoke", "POST", key=key, etag=tag)
        self.assertEqual(revoked["state"], "revoked")
        self.assertEqual(self.call(path+":revoke", "POST", key=key, etag=tag)[0], revoked)
        self.call(path+":publish", "POST", 409, key=key, etag=response["ETag"])
        self.assertEqual(self.call(path)[0], revoked)


if __name__ == "__main__":
    http.BINARY = os.environ["ORION_TEST_CONTROL"]
    http.PROJECT = os.environ["ORION_TEST_PROJECT"]
    http.BASE = f"/v1/projects/{http.PROJECT}"
    phase, = sys.argv[1:]
    if phase not in {"publish", "revoke"}:
        raise SystemExit("expected publish or revoke")
    unittest.main(argv=[sys.argv[0], "Catalog.test_" + phase], verbosity=2)
