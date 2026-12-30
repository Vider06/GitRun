#!/usr/bin/env python3
"""Real PID-1 integration tests for GitRun's systemd, OpenRC and runit Control Manager."""
import argparse, os, shutil, subprocess, sys, tempfile, time, uuid
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]; SOCK="/run/gitrun-control/manager.sock"
S={
"systemd":("ubuntu:24.04","systemd","apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y systemd systemd-sysv python3 util-linux passwd procps"),
"openrc":("alpine:3.22","openrc-init","apk add --no-cache openrc python3 shadow util-linux procps && rc-update add devfs sysinit && rc-update add procfs sysinit && rc-update add sysfs sysinit && rc-update add local default"),
"runit":("voidlinux/voidlinux:latest","runit","xbps-install -Sy runit-void python3 shadow util-linux procps")}
PROBE=r'''import json,socket
q={"operation":"read","action":"first_run","args":{}}
with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as s:
 s.settimeout(8);s.connect("/run/gitrun-control/manager.sock");s.sendall(json.dumps(q).encode()+b"\n");b=b""
 while b"\n" not in b:b+=s.recv(65536)
r=json.loads(b.split(b"\n",1)[0])
if r.get("ok") is not True or "result" not in r:raise SystemExit(repr(r))
print("IPC_OK")
'''
DENY=r'''import socket
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
try:s.connect("/run/gitrun-control/manager.sock")
except PermissionError:print("DENIED")
else:raise SystemExit("outsider connected")
finally:s.close()
'''
def run(a,timeout=120,check=True,capture=False):
 p=subprocess.run(a,text=True,stdout=subprocess.PIPE if capture else None,stderr=subprocess.STDOUT if capture else None,timeout=timeout,check=False)
 if check and p.returncode:raise RuntimeError(f"{' '.join(a)} exited {p.returncode}\n{p.stdout or ''}")
 return p
def quote(v):return "'"+v.replace("'","'\\''")+"'"
class Case:
 def __init__(self,n,b):
  self.n=n;self.image,self.init,self.prepare=S[n];self.b=b;self.c="gitrun-e2e-"+n+"-"+uuid.uuid4().hex[:8];self.t=tempfile.TemporaryDirectory();self.d=Path(self.t.name)
 def dkr(self,*a,**k):return run(["docker",*a],**k)
 def x(self,s,**k):return self.dkr("exec","-u","0",self.c,"sh","-ec",s,**k)
 def start(self):
  self.dkr("pull",self.image,timeout=900)
  self.dkr("run","-d","--privileged","--cgroupns=host","--name",self.c,"--tmpfs","/run","--tmpfs","/run/lock","-v","/sys/fs/cgroup:/sys/fs/cgroup:rw","-e","container=docker","--entrypoint","/bin/sh",self.image,"-ec",self.prepare+" && mkdir -p /run /run/lock /sys/fs/cgroup && exec /sbin/init",timeout=180)
  end=time.monotonic()+180
  while time.monotonic()<end:
   p=self.x("ps -p 1 -o comm=",check=False,capture=True)
   if p.returncode==0 and self.init in p.stdout.lower():return
   time.sleep(2)
  raise RuntimeError(f"{self.n}: expected {self.init} as PID 1; "+self.dkr("logs",self.c,check=False,capture=True).stdout)
 def cp(self,src,dst):self.dkr("cp",str(src),f"{self.c}:{dst}")
 def install(self):
  for name,src in {"bin":self.b,"launcher":ROOT/"packaging/gitrun-service","unit":ROOT/"systemd/gitrun-control.service","openrc":ROOT/"packaging/openrc/gitrun-control","run":ROOT/"packaging/runit/gitrun-control/run","log":ROOT/"packaging/runit/gitrun-control/log/run"}.items():shutil.copy2(src,self.d/name)
  self.x("mkdir -p /usr/local/bin /usr/libexec/gitrun /etc/gitrun /var/log/gitrun")
  self.cp(self.d/"bin","/usr/local/bin/gitrun");self.cp(self.d/"launcher","/usr/libexec/gitrun/gitrun-service")
  self.x("chmod 0755 /usr/local/bin/gitrun /usr/libexec/gitrun/gitrun-service && groupadd -f gitrun-control && (id gitrun-ci >/dev/null 2>&1 || useradd -M -s /bin/sh -G gitrun-control gitrun-ci) && (id gitrun-outsider >/dev/null 2>&1 || useradd -M -s /bin/sh gitrun-outsider) && printf 'GITRUN_REPOSITORIES=Vider06/GitRun\\n' >/etc/gitrun/gitrun.env && chmod 0600 /etc/gitrun/gitrun.env && chmod 0750 /var/log/gitrun")
  if self.n=="systemd":
   self.cp(self.d/"unit","/etc/systemd/system/gitrun-control.service");self.x("chmod 0644 /etc/systemd/system/gitrun-control.service && systemctl daemon-reload")
  elif self.n=="openrc":self.cp(self.d/"openrc","/etc/init.d/gitrun-control");self.x("chmod 0755 /etc/init.d/gitrun-control")
  else:
   self.x("mkdir -p /etc/sv/gitrun-control/log /var/service");self.cp(self.d/"run","/etc/sv/gitrun-control/run");self.cp(self.d/"log","/etc/sv/gitrun-control/log/run");self.x("chmod 0755 /etc/sv/gitrun-control/run /etc/sv/gitrun-control/log/run")
 def start_service(self):
  if self.n=="systemd":self.x("systemctl enable --now gitrun-control.service")
  elif self.n=="openrc":self.x("rc-update add gitrun-control default && rc-service gitrun-control start")
  else:self.x("ln -sfn /etc/sv/gitrun-control /var/service/gitrun-control && sv up /var/service/gitrun-control")
 def stop(self):
  if self.n=="systemd":self.x("systemctl stop gitrun-control.service",check=False)
  elif self.n=="openrc":self.x("rc-service gitrun-control stop",check=False)
  else:self.x("sv down /var/service/gitrun-control",check=False)
 def wait(self,present=True):
  end=time.monotonic()+50
  while time.monotonic()<end:
   if self.x(f"test {'-S' if present else '! -e'} {SOCK}",check=False).returncode==0:return
   time.sleep(1)
  raise RuntimeError(f"{self.n}: socket did not become {'ready' if present else 'absent'}")
 def probe(self):
  if "IPC_OK" not in self.x("python3 -c "+quote(PROBE),capture=True,timeout=20).stdout:raise RuntimeError("IPC response missing")
  if "DENIED" not in self.x("runuser -u gitrun-outsider -- python3 -c "+quote(DENY),capture=True,timeout=20).stdout:raise RuntimeError("socket permissions allow outsider")
 def restart(self):
  self.stop();self.wait(False);self.start_service();self.wait();self.probe()
 def crash(self):
  self.x("pkill -KILL -x gitrun",check=False);end=time.monotonic()+60
  while time.monotonic()<end:
   if self.x(f"test -S {SOCK}",check=False).returncode==0:
    try:self.probe();print(self.n+": crash recovery PASS");return
    except Exception:pass
   time.sleep(2)
  raise RuntimeError("supervisor failed to recover Control Manager")
 def disabled_upgrade(self):
  self.stop()
  if self.n=="systemd":
   self.x("systemctl disable gitrun-control.service && systemctl daemon-reload")
   p=self.x("systemctl is-enabled gitrun-control.service",check=False,capture=True)
   if p.returncode==0 or p.stdout.strip()!="disabled":raise RuntimeError("systemd disable failed")
  elif self.n=="openrc":
   self.x("rc-update del gitrun-control default",check=False)
   if self.x("rc-update show default | grep -F gitrun-control",check=False).returncode==0:raise RuntimeError("OpenRC disable failed")
  else:
   self.x("rm -f /var/service/gitrun-control")
   if self.x("test -L /var/service/gitrun-control",check=False).returncode==0:raise RuntimeError("runit disable failed")
  self.cp(self.d/"bin","/usr/local/bin/.gitrun-next");self.x("chmod 0755 /usr/local/bin/.gitrun-next && mv -f /usr/local/bin/.gitrun-next /usr/local/bin/gitrun")
  if self.n=="systemd":
   self.cp(self.d/"unit","/etc/systemd/system/gitrun-control.service");self.x("systemctl daemon-reload")
   p=self.x("systemctl is-enabled gitrun-control.service",check=False,capture=True)
   if p.returncode==0 or p.stdout.strip()!="disabled":raise RuntimeError("upgrade re-enabled systemd service")
  elif self.n=="openrc":
   self.cp(self.d/"openrc","/etc/init.d/gitrun-control")
   if self.x("rc-update show default | grep -F gitrun-control",check=False).returncode==0:raise RuntimeError("upgrade re-enabled OpenRC service")
  else:
   self.cp(self.d/"run","/etc/sv/gitrun-control/run");self.cp(self.d/"log","/etc/sv/gitrun-control/log/run")
   if self.x("test -L /var/service/gitrun-control",check=False).returncode==0:raise RuntimeError("upgrade re-enabled runit service")
  if self.x(f"test ! -e {SOCK}",check=False).returncode:raise RuntimeError("disabled service started during upgrade")
  print(self.n+": disabled-state upgrade preservation PASS")
 def uninstall(self):
  self.stop()
  if self.n=="systemd":self.x("systemctl disable gitrun-control.service 2>/dev/null || true; rm -f /etc/systemd/system/gitrun-control.service; systemctl daemon-reload")
  elif self.n=="openrc":self.x("rc-update del gitrun-control default 2>/dev/null || true; rm -f /etc/init.d/gitrun-control")
  else:self.x("rm -f /var/service/gitrun-control; rm -rf /etc/sv/gitrun-control")
  self.x("rm -f /usr/local/bin/gitrun /usr/libexec/gitrun/gitrun-service /etc/gitrun/gitrun.env; rmdir /etc/gitrun 2>/dev/null || true; groupdel gitrun-control 2>/dev/null || true");self.wait(False)
  for p in ("/usr/local/bin/gitrun","/usr/libexec/gitrun/gitrun-service","/etc/systemd/system/gitrun-control.service","/etc/init.d/gitrun-control","/etc/sv/gitrun-control/run","/var/service/gitrun-control"):
   if self.x(f"test -e {p} || test -L {p}",check=False).returncode==0:raise RuntimeError(f"uninstall left {p}")
  print(self.n+": uninstall cleanup PASS")
 def close(self):self.dkr("rm","-f",self.c,check=False);self.t.cleanup()
def main():
 a=argparse.ArgumentParser();a.add_argument("--binary",type=Path,required=True);b=a.parse_args().binary.resolve()
 if sys.platform!="linux":raise SystemExit("Linux host required")
 if not b.is_file() or not os.access(b,os.X_OK):raise SystemExit(f"missing executable {b}")
 if shutil.which("docker") is None or run(["docker","info"],timeout=30,check=False,capture=True).returncode:raise SystemExit("Docker daemon required; simulated service managers are forbidden")
 errors=[]
 for n in ("systemd","openrc","runit"):
  t=Case(n,b)
  try:
   print("=== "+n+" real PID-1 runtime ===",flush=True);t.start();t.install();t.start_service();t.wait();t.probe();t.restart();t.crash();t.disabled_upgrade();t.uninstall()
  except Exception as e:errors.append(f"{n}: {e}");print(f"::error::{n}: {e}",file=sys.stderr)
  finally:t.close()
 if errors:raise SystemExit("\n".join(errors))
 print("Native service-manager runtime E2E: PASS")
if __name__=="__main__":main()
