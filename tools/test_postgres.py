"""Test the disposable PostgreSQL launcher without a database installation."""
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import postgres


class Launcher(unittest.TestCase):
    def test_require_matching_tools(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, ORION_PG_BINDIR=tmp):
            with self.assertRaisesRegex(SystemExit, "Missing"):
                postgres.binaries()
            for tool in ("initdb", "postgres", "pg_isready"):
                (Path(tmp) / tool).touch(mode=0o700)
            with patch.object(postgres.sp, "check_output", side_effect=[
                    "initdb (PostgreSQL) 16.8", "pg_isready (PostgreSQL) 17.0"]):
                with self.assertRaisesRegex(SystemExit, "Expected PostgreSQL 16"):
                    postgres.binaries()

    @patch.object(postgres.os, "geteuid", return_value=501)
    @patch.object(postgres.pwd, "getpwuid")
    @patch.object(postgres, "binaries", return_value=Path("/bin"))
    @patch.object(postgres.sp, "Popen")
    @patch.object(postgres.sp, "run")
    def test_private_cluster_and_failure_cleanup(self, run, popen, _bins, user, _uid):
        user.return_value.pw_name = "tester"
        server = popen.return_value
        server.poll.return_value = None
        server.wait.return_value = 0
        run.return_value.returncode = 0
        with patch.dict(os.environ, PGHOST="external", PGDATA="/existing", DATABASE_URL="external"):
            with self.assertRaisesRegex(SystemExit, "143"):
                with postgres.cluster() as env:
                    socket = Path(env["ORION_TEST_PG_SOCKET"])
                    self.assertEqual(socket.stat().st_mode & 0o777, 0o700)
                    self.assertFalse({"PGHOST", "PGDATA", "DATABASE_URL"}.intersection(env))
                    self.assertIn("peer map=orion_test", (socket / "hba.conf").read_text())
                    self.assertEqual((socket / "ident.conf").read_text(), 'orion_test "tester" orion_http\n')
                    postgres.terminate(signal.SIGTERM, None)
        init = run.call_args_list[0].args[0]
        self.assertIn("--auth-local=peer", init)
        self.assertIn("--auth-host=reject", init)
        args = popen.call_args.args[0]
        self.assertEqual(args[args.index("-h") + 1], "")
        self.assertEqual(args[args.index("-k") + 1], str(socket))
        self.assertIn("wal_compression=on", args)
        self.assertIn("max_wal_size=256MB", args)
        self.assertFalse({"fsync=off", "synchronous_commit=off", "full_page_writes=off"}.intersection(args))
        server.send_signal.assert_called_once_with(signal.SIGINT)
        server.wait.assert_called_once()
        self.assertFalse(socket.exists())

    @patch.object(postgres.os, "geteuid", return_value=501)
    @patch.object(postgres.pwd, "getpwuid")
    @patch.object(postgres, "binaries", return_value=Path("/bin"))
    @patch.object(postgres.sp, "Popen")
    @patch.object(postgres.sp, "run")
    def test_failed_shutdown_cannot_pass_a_successful_suite(self, run, popen, _bins, user, _uid):
        user.return_value.pw_name = "tester"
        server = popen.return_value
        server.poll.return_value = None
        server.wait.return_value = 1
        run.return_value.returncode = 0
        with self.assertRaisesRegex(SystemExit, "shut down cleanly"):
            with postgres.cluster() as env:
                socket = Path(env["ORION_TEST_PG_SOCKET"])
        self.assertFalse(socket.exists())
        server.send_signal.assert_called_once_with(signal.SIGINT)

    @patch.object(postgres.signal, "signal")
    @patch.object(postgres, "cluster")
    def test_catalog_requires_the_disposable_linux_job(self, cluster, _signal):
        for platform, runner, repo in [
            ("darwin", "github-hosted", "tanzil7890/orion"),
            ("linux", "self-hosted", "tanzil7890/orion"),
            ("linux", "github-hosted", "elsewhere/orion"),
        ]:
            with patch.object(postgres.sys, "platform", platform), patch.dict(
                os.environ, RUNNER_ENVIRONMENT=runner, GITHUB_REPOSITORY=repo
            ), self.assertRaisesRegex(SystemExit, "disposable Linux"):
                postgres.main(catalog=True)
        cluster.assert_not_called()

    @patch.object(postgres.signal, "signal")
    @patch.object(postgres, "cluster")
    @patch.object(postgres.sp, "run")
    def test_forward_test_failure(self, run, cluster, _signal):
        run.return_value = subprocess.CompletedProcess([], 101)
        self.assertEqual(postgres.main(), 101)
        run.assert_called_once_with(postgres.CARGO, cwd=postgres.ROOT,
                                    env=cluster.return_value.__enter__.return_value)


    @patch.object(postgres.signal, "signal")
    @patch.object(postgres, "cluster")
    @patch.object(postgres.sp, "run")
    def test_reconciler_runs_in_the_same_private_cluster(self, run, cluster, _signal):
        run.side_effect = [subprocess.CompletedProcess([], status) for status in (0, 101)]
        self.assertEqual(postgres.main(), 101)
        run.assert_called_with(postgres.RECONCILE, cwd=postgres.ROOT,
                               env=cluster.return_value.__enter__.return_value)


    @patch.object(postgres.signal, "signal")
    @patch.object(postgres, "cluster")
    @patch.object(postgres.sp, "run")
    def test_http_suite_failure_is_reported(self, run, cluster, _signal):
        run.side_effect = [subprocess.CompletedProcess([], status) for status in (0, 0, 101)]
        self.assertEqual(postgres.main(), 101)
        run.assert_called_with(postgres.HTTP, cwd=postgres.ROOT,
                               env=cluster.return_value.__enter__.return_value)


if __name__ == "__main__":
    unittest.main()
