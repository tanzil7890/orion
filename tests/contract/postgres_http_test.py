"""Run the same loopback contract with a fresh restricted database per case."""
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
import unittest

import http_test as http


class Durable(http.Lifecycle):
    mode = "postgres-model"

    def settings(self):
        socket = Path(os.environ["ORION_TEST_PG_SOCKET"])
        self.assertEqual(socket.parent, Path("/tmp"))
        self.assertTrue(socket.name.startswith("orion-pg-"))
        self.db = os.environ["ORION_TEST_DB"]
        self.assertRegex(self.db, r"^test_[0-9a-f]{32}$")
        self.psql = [os.environ["ORION_TEST_PSQL"], "-XAtq", "-v", "ON_ERROR_STOP=1",
                     "-h", str(socket), "-U", os.environ["ORION_TEST_PG_USER"], "-d", self.db]
        self.assertEqual(Path(self.sql("SHOW data_directory")).resolve(), (socket / "data").resolve())
        return dict(ORION__CONTROL__RUNTIME=self.mode,
                    ORION__CONTROL__ORG_ID=os.environ["ORION_TEST_ORG"],
                    ORION__CONTROL__DB_SOCKET=str(socket),
                    ORION__CONTROL__DB_NAME=self.db, ORION__CONTROL__DB_USER="orion_http")

    def sql(self, statement):
        return subprocess.check_output(self.psql + ["-c", statement], text=True, timeout=5).strip()

    def crash(self):
        self.server.kill()
        self.server.wait(timeout=5)
        self.server.stdout.close()

    def test_persistent_cursor_and_disconnect(self):
        key = secrets.token_hex(16)
        first, _ = self.call(http.BOXES, "POST", 202, http.CREATE, key)
        self.wait(first, "ready")
        second, _ = self.call(http.BOXES, "POST", 202, http.CREATE, secrets.token_hex(16))
        self.wait(second, "ready")
        page, _ = self.call(http.BOXES + "?limit=1")
        self.crash()
        self.launch()
        self.call(http.BOXES, "POST", 202, http.CREATE, secrets.token_hex(16))
        path = http.BOXES + "?limit=1&page_token=" + page["next_page_token"]
        rest, _ = self.call(path)
        self.assertEqual(rest["items"][0]["metadata"]["id"], second["resource_id"])
        self.assertIsNone(rest["next_page_token"])
        # Remove the test login and terminate only this private database's sessions.
        self.sql("ALTER ROLE orion_http NOLOGIN")
        try:
            self.sql("SELECT pg_terminate_backend(pid, 2000) FROM pg_stat_activity "
                     "WHERE datname=current_database() AND usename='orion_http'")
            self.call("/health/live", auth=False)
            self.call("/health/ready", expect=503, auth=False)
            self.call(http.BOXES, expect=503)
            self.call(http.BOXES, "POST", 503, http.CREATE, key)
        finally:
            self.sql("ALTER ROLE orion_http LOGIN")
        self.call("/health/ready", auth=False)
        self.assertEqual(self.call(http.BOXES, "POST", 202, http.CREATE, key)[0]["id"], first["id"])
        self.assertEqual(len(self.call(http.BOXES)[0]["items"]), 3)

    def test_recover_every_phase(self):
        # A private fixture trigger holds the *next* transition back. Kill
        # the real service after the preceding commit, then reopen the gate.
        self.sql("""
            CREATE TABLE public.gate (phase smallint);
            INSERT INTO public.gate VALUES (2);
            GRANT SELECT ON public.gate TO orion_http;
            CREATE FUNCTION public.test_phase() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.phase IS DISTINCT FROM OLD.phase AND NEW.phase=(SELECT phase FROM public.gate) THEN
                    RAISE EXCEPTION 'transition interrupted';
                END IF;
                RETURN NEW;
            END $$;
            CREATE TRIGGER hold_phase BEFORE UPDATE ON orion.sandboxes
                FOR EACH ROW EXECUTE FUNCTION public.test_phase();
        """)
        path, tag = http.BOXES, None
        interrupted = set()
        for suffix, method, phases in [
            ("", "POST", [(2, "pending"), (3, "placing"), (4, "starting"), (0, "ready")]),
            (":hibernate", "POST", [(6, "ready"), (7, "hibernating"), (0, "hibernated")]),
            (":resume", "POST", [(8, "hibernated"), (4, "resuming"), (0, "ready")]),
            ("", "DELETE", [(12, "ready"), (13, "deleting"), (0, "deleted")]),
        ]:
            key = secrets.token_hex(16)
            request = (path + suffix, method, 202, http.CREATE if tag is None else None, key, tag)
            self.sql(f"UPDATE public.gate SET phase={phases[0][0]}")
            op, _ = self.call(*request)
            path = http.BOXES + "/" + op["resource_id"]
            for i, (gate, phase) in enumerate(phases):
                if i:
                    self.crash()
                    interrupted.update(self.sql(
                        "SELECT token FROM orion.outbox WHERE token IS NOT NULL"
                    ).splitlines())
                    self.sql(f"UPDATE public.gate SET phase={gate}")
                    self.launch()
                if gate:
                    for _ in range(150):
                        obj, _ = self.call(path)
                        if obj["status"]["phase"] == phase:
                            break
                        time.sleep(0.01)
                    else:
                        self.fail((phase, obj))
                else:
                    tag = self.wait(op, phase)
                    retry, _ = self.call(*request)
                    self.assertEqual((retry["id"], retry["state"]), (op["id"], "succeeded"))
        for reason in ("pending", "dispatch", "success", "replay"):
            self.assertEqual(self.sql("SELECT count(*) FROM orion.operation_events "
                                      f"WHERE reason='{reason}'"), "4")
        for _ in range(100):
            pending = self.sql(
                "SELECT coalesce(token::text, '-'), "
                "greatest(0, extract(epoch FROM lease_until - clock_timestamp())) "
                "FROM orion.outbox WHERE delivered_at IS NULL"
            )
            if not pending:
                break
            # A crash between claim and acknowledgement leaves a real 30s
            # lease. Wait only if every remaining event belongs to a dead
            # dispatcher. Never extend or supersede a claim in the fixture.
            claims = [row.split("|") for row in pending.splitlines()]
            if all(token in interrupted and 0 < float(left) <= 30 for token, left in claims):
                time.sleep(max(float(left) for _, left in claims))
                interrupted.clear()
            else:
                time.sleep(0.02)
        else:
            self.fail("undelivered outbox entries after recovery")
        self.assertEqual(self.sql("SELECT (SELECT count(*) FROM orion.outbox)="
                                  "(SELECT count(*) FROM orion.inbox)"), "t")


if __name__ == "__main__":
    if sys.argv[1:] == ["--cases"]:
        for name in unittest.defaultTestLoader.getTestCaseNames(Durable):
            print("Durable." + name)
        sys.exit()
    http.BINARY = os.environ["ORION_TEST_CONTROL"]
    http.PROJECT = os.environ["ORION_TEST_PROJECT"]
    http.BASE = f"/v1/projects/{http.PROJECT}"
    http.BOXES = http.BASE + "/sandboxes"
    unittest.main(verbosity=2)
