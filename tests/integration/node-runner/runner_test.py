"""Linux process tests. Each test owns its local sockets and disposable children."""
from contextlib import contextmanager
import json
import os
import secrets
import select
import signal
import socket
import struct
import subprocess
import sys
import time
import unittest

SUFFIX = "_018f7465-04d4-7000-8000-000000000001"
LEASE = {"scope": {"org":"org"+SUFFIX, "project":"prj"+SUFFIX},
         "sandbox":"sbx"+SUFFIX, "generation":1, "fence":1}
NODE = "target/debug/orion-node"
RUNNER = "target/debug/orion-runner"

def read_exact(stream, count):
    buf = bytearray()
    while len(buf)<count:
        block = stream.recv(count-len(buf))
        if not block:
            raise EOFError("unexpected end of frame")
        buf.extend(block)
    return bytes(buf)

def exchange(stream, sequence, command):
    request = {"version":1, "id":f"req_018f7465-04d4-7000-8000-{sequence+1:012x}",
               "sequence":sequence,"deadline_ms":500,"command":command}
    data = json.dumps(request).encode()
    stream.sendall(struct.pack(">I",len(data))+data)
    size, = struct.unpack(">I",read_exact(stream,4))
    if not 1 <= size <= 8192:
        raise ValueError("reply size")
    reply = json.loads(read_exact(stream,size))
    if any(request[k]!=reply[k] for k in ("version","id","sequence")):
        raise ValueError("reply mismatch")
    return reply["outcome"]

@contextmanager
def child():
    with socket.socket(socket.AF_UNIX) as server:
        name = secrets.token_hex(16)
        server.bind("\0"+name)
        server.listen(1)
        server.settimeout(3)
        proc = subprocess.Popen([RUNNER,name,str(os.getpid())], env={},
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        try:
            stream,_ = server.accept()
            with stream:
                stream.settimeout(2)
                creds = stream.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12)
                pid,uid,_ = struct.unpack("3i",creds)
                if (pid,uid)!=(proc.pid,os.geteuid()):
                    raise PermissionError("unexpected peer")
                yield proc,stream
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=3)

def activate(stream, duration=2500):
    if exchange(stream,0,{"kind":"hello","min":1,"max":1})!="accepted":
        raise ValueError("negotiation")
    desc = {"kind":"activate", "lease":LEASE, "lease_ms":duration,
            "artifact":"dev_v1","policy":"deny_all",
            "limits":{"memory_mib":64,"cpu_millis":100}}
    if exchange(stream,1,desc)!="accepted":
        raise ValueError("activation")

class Runner(unittest.TestCase):
    def test_repeated_cleanup(self):
        for _ in range(10):
            run=subprocess.run([NODE,"dev-smoke"],check=True,capture_output=True,text=True,timeout=8)
            rows=[json.loads(s) for s in run.stdout.splitlines()]
            self.assertEqual(len(rows),2)
            self.assertNotEqual(rows[0]["sandbox"],rows[1]["sandbox"])
            for row in rows:
                self.assertEqual(row["values"],[0,1,2])
                self.assertTrue(row["terminated"])
                self.assertFalse(os.path.exists(f'/proc/{row["runner_pid"]}'))

    def test_stale_fence_and_replayed_sequence(self):
        for sequence,lease,err in [(2,dict(LEASE,fence=2),"stale_fence"),
                                   (2,dict(LEASE,generation=2),"stale_fence"),
                                   (1,LEASE,"invalid_argument")]:
            with child() as (p,s):
                activate(s)
                result=exchange(s,sequence,{"kind":"terminate","lease":lease})
                self.assertEqual(result,{"rejected":err})
                self.assertNotEqual(p.wait(timeout=2),0)

    def test_replay_activation_and_stale_mutations(self):
        old = dict(LEASE, fence=2)
        for command,reason in [
            ({"kind":"activate","lease":old,"lease_ms":500,"artifact":"dev_v1",
              "policy":"deny_all","limits":{"cpu_millis":100,"memory_mib":64}},"conflict"),
            ({"kind":"exec","lease":old,"fixture":"increment"},"stale_fence"),
            ({"kind":"cancel","target":"req"+SUFFIX,"lease":old},"stale_fence"),
        ]:
            with child() as (p,s):
                activate(s)
                self.assertEqual(exchange(s,2,command),{"rejected":reason})
                self.assertNotEqual(p.wait(timeout=2),0)

    def test_untrusted_length_and_disconnect(self):
        for payload in (b"\xff"*4,b"\0"*4,b"\0\0\0\1\xff",b"\0\0\0\x08{}"):
            with child() as (p,s):
                s.sendall(payload)
                s.shutdown(socket.SHUT_WR)
                self.assertNotEqual(p.wait(timeout=2),0)

    def test_expired_lease(self):
        with child() as (p,s):
            activate(s,200)
            self.assertNotEqual(p.wait(timeout=2),0)

    def test_lost_runner(self):
        with child() as (p,s):
            activate(s)
            p.kill()
            self.assertEqual(p.wait(timeout=2),-signal.SIGKILL)
            self.assertEqual(s.recv(1),b"")

    def test_lost_supervisor(self):
        parent=subprocess.Popen([sys.executable,__file__,"--own-child"],
                                stdout=subprocess.PIPE,text=True)
        try:
            readable,_,_=select.select([parent.stdout],[],[],5)
            self.assertTrue(readable)
            pid=int(parent.stdout.readline())
            fd=os.pidfd_open(pid)
            try:
                parent.kill()
                parent.wait(timeout=2)
                readable,_,_=select.select([fd],[],[],2)
                self.assertTrue(readable,"runner survived supervisor")
            finally:
                os.close(fd)
        finally:
            parent.kill()
            parent.wait(timeout=2)
            parent.stdout.close()

    def test_real_admission_stays_closed(self):
        run=subprocess.run([NODE,"doctor"],capture_output=True,text=True,timeout=3)
        self.assertEqual(run.returncode,1)
        self.assertFalse(json.loads(run.stdout)["admitted"])

if __name__=="__main__":
    if sys.argv[1:]==["--own-child"]:
        with child() as (proc,stream):
            activate(stream,10000)
            print(proc.pid,flush=True)
            time.sleep(10)
    else:
        unittest.main(verbosity=2)
