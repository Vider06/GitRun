#!/usr/bin/env python3
"""Python-owned implementations of core GitRun CI workflow operations."""
import os,re,shutil,subprocess,sys,tempfile,time,urllib.request
from datetime import datetime,timezone
from pathlib import Path
ROOT=Path(os.environ.get("GITHUB_WORKSPACE",Path.cwd())).resolve()
def ghfile(var,data):
 p=os.getenv(var)
 if p:
  with open(p,"a",encoding="utf-8") as f:f.write(data)
def run(args,env=None,check=True,capture=False,cwd=ROOT):
 print("+"," ".join(args),flush=True)
 p=subprocess.run(args,cwd=cwd,env=env,text=True,capture_output=capture,check=False)
 if check and p.returncode:raise subprocess.CalledProcessError(p.returncode,args)
 return p
def start_clock():
 now=int(time.time());ghfile("GITHUB_ENV",f"GITRUN_JOB_STARTED={now}\n")
 ghfile("GITHUB_ENV",f"GITRUN_JOB_STARTED_UTC={datetime.now(timezone.utc):%Y-%m-%dT%H:%M:%SZ}\n")
def verify_variables():
 names=("GITRUN_CI_CACHE_SAVE_PR","GITRUN_CI_FRESH_CACHE","GITRUN_CI_VERBOSE","GITRUN_CI_UPLOAD_ARTIFACTS","GITRUN_UPLOAD_LOG_ARTIFACTS","GITRUN_RUNNER_MODE","GITRUN_CI_FULL_RUN","GITRUN_CI_GC_DRY_RUN")
 rows=["| Variable | Current repository value |","|---|---|"]+[f"| {n} | {os.getenv(n) or '<unset>'} |" for n in names]
 table="\n".join(rows)+"\n";print("### Repository CI variables\n\n"+table)
 temp=Path(os.getenv("RUNNER_TEMP",tempfile.gettempdir()));temp.mkdir(parents=True,exist_ok=True)
 (temp/"gitrun-variables-details.md").write_text(table,encoding="utf-8")
 started=int(os.getenv("GITRUN_JOB_STARTED",str(int(time.time()))))
 ghfile("GITHUB_ENV",f"GITRUN_VERIFY_SECS={int(time.time())-started}\n")
def detect():
 files=run(["git","ls-files"],capture=True).stdout.splitlines()
 has=lambda pattern:any(re.search(pattern,x) for x in files)
 vals={"rust":has(r"^Cargo\.toml$"),"python":has(r"\.py$"),"powershell":has(r"\.ps1$"),"node":has(r"(^|/)package\.json$"),"shell":has(r"\.sh$"),"workflows":has(r"^\.github/workflows/[^/]+\.ya?ml$"),"dockerfiles":has(r"(^|/)Dockerfile[^/]*$")}
 docker_cfg=has(r"^docker-compose\.ya?ml$|^docker/([^/]+/)*Dockerfile[^/]*$")
 tauri=has(r"^crates/gitrun-dashboard-tauri/src-tauri/Cargo\.toml$") and has(r"^crates/gitrun-dashboard-tauri/package\.json$")
 docker=False
 if docker_cfg:
  docker=shutil.which("docker") is not None and Path("/var/run/docker.sock").is_socket()
  if docker:docker=run(["docker","info"],check=False).returncode==0
  if not docker:print(f"::warning::Docker files exist but no usable daemon is available on {os.getenv('RUNNER_NAME','unknown')}.")
 docs=False
 if os.getenv("EVENT")=="pull_request" and os.getenv("FULL_RUN")!="true":
  p=run(["git","diff","--name-only","HEAD^1","HEAD"],check=False,capture=True)
  ex=re.compile(r"^(docs/|LICENSE|CODEOWNERS|\.github/(ISSUE_TEMPLATE|PULL_REQUEST_TEMPLATE)/)|\.(md|mdx|txt|rst)$")
  if p.returncode==0 and p.stdout.strip() and all(ex.search(x) for x in p.stdout.splitlines()):
   docs=True
   for k in ("rust","python","node"):vals[k]=False
   tauri=docker=False
   print("::notice::docs-only pull request: Rust, Python, Node, Tauri and Docker jobs are skipped (use full_run to force)")
 vals.update(docker=docker,tauri=tauri,docs_only=docs)
 for k,v in vals.items():print(f"{k}={'true' if v else 'false'}")
 ghfile("GITHUB_OUTPUT","".join(f"{k}={'true' if v else 'false'}\n" for k,v in vals.items()))
 lines=["### Detected components","","| Component | Active |","|---|---|"]+[f"| {k} | {'yes' if v else 'no'} |" for k,v in vals.items()]
 ghfile("GITHUB_STEP_SUMMARY","\n".join(lines)+"\n\n")
def configure_rust():
 root=ROOT/".gitrun-ci";(root/"cargo").mkdir(parents=True,exist_ok=True);(root/"rustup").mkdir(parents=True,exist_ok=True)
 tmp=Path(os.environ["RUNNER_TEMP"])/"tmp";tmp.mkdir(parents=True,exist_ok=True)
 vals={"CARGO_HOME":root/"cargo","RUSTUP_HOME":root/"rustup","TMPDIR":tmp,"RUSTUP_TOOLCHAIN":os.environ["RUST_VERSION"]}
 ghfile("GITHUB_ENV","".join(f"{k}={v}\n" for k,v in vals.items()));ghfile("GITHUB_PATH",str(root/"cargo"/"bin")+"\n")
def install_rust():
 bindir=Path(os.environ["CARGO_HOME"])/"bin";bindir.mkdir(parents=True,exist_ok=True)
 env=os.environ.copy();env["PATH"]=str(bindir)+os.pathsep+env.get("PATH","")
 if shutil.which("rustup",path=env["PATH"]) is None:
  target_map={("Linux","X64"):"x86_64-unknown-linux-gnu",("Linux","ARM64"):"aarch64-unknown-linux-gnu"}
  host=target_map.get((os.getenv("RUNNER_OS","Linux"),os.getenv("RUNNER_ARCH","X64")))
  if not host:raise RuntimeError(f"Unsupported rustup bootstrap host: {os.getenv('RUNNER_OS')}/{os.getenv('RUNNER_ARCH')}")
  installer=Path(os.environ["RUNNER_TEMP"])/"rustup-init"
  url=f"https://static.rust-lang.org/rustup/dist/{host}/rustup-init"
  with urllib.request.urlopen(url,timeout=60) as response:installer.write_bytes(response.read())
  installer.chmod(0o755)
  env["RUSTUP_INIT_SKIP_PATH_CHECK"]="yes"
  run([str(installer),"-y","--profile","minimal","--default-toolchain","none","--no-modify-path"],env)
 args=["rustup","toolchain","install",os.environ["RUST_VERSION"],"--profile","minimal","--no-self-update"]
 for c in filter(None,os.getenv("RUST_COMPONENTS","").split(",")):args+=["-c",c]
 run(args,env);run(["rustup","default",os.environ["RUST_VERSION"]],env)
 if (ROOT/"rust-toolchain").exists() or (ROOT/"rust-toolchain.toml").exists():print("::notice::CI RUSTUP_TOOLCHAIN overrides the repository toolchain file")
 run(["rustc","-vV"],env);run(["cargo","--version"],env)
def install_yaml_parser():
 try:
  import yaml  # noqa: F401
  print("PyYAML already available");return
 except ImportError:pass
 version="6.0.2";target=Path(os.environ["RUNNER_TOOL_CACHE"])/"gitrun-tools"/"pyyaml"/version
 if not (target/"yaml").is_dir():
  target.mkdir(parents=True,exist_ok=True)
  run([sys.executable,"-m","pip","install","--quiet","--disable-pip-version-check","--no-cache-dir","--target",str(target),f"pyyaml=={version}"])
 old=os.getenv("PYTHONPATH","")
 ghfile("GITHUB_ENV",f"PYTHONPATH={target}{os.pathsep+old if old else ''}\n")
def set_version():
 version="".join((ROOT/"version.txt").read_text(encoding="utf-8").split())
 if not version:raise RuntimeError("version.txt is empty")
 ghfile("GITHUB_ENV",f"VERSION_NUMBER={version}\nVERSION=v{version}\n")
 print(f"Release version: {version}")
def restore_canonical():
 src=ROOT/"canonical"/"gitrun"
 if not src.is_file() or src.stat().st_size==0:raise FileNotFoundError(f"missing or empty canonical executable: {src}")
 src.chmod(0o755)
 if os.getenv("TARGET"):
  dst=src.with_name("gitrun-"+os.environ["TARGET"])
  src.replace(dst)
def validate_cargo_lockfiles():
 raw=run(["git","ls-files","-z"],capture=True).stdout;locks=[]
 for name in filter(None,raw.split("\0")):
  path=ROOT/name
  if name=="Cargo.lock":locks.append(name)
  elif path.is_file():
   try:first=path.open(encoding="utf-8").readline()
   except (OSError,UnicodeError):continue
   if first.startswith("# This file is automatically @generated by Cargo."):locks.append(name)
 if not locks:raise RuntimeError("No Cargo lockfile was discovered in the repository")
 print(f"Discovered Cargo lockfiles ({len(locks)}):\n"+"\n".join("  - "+x for x in locks))
 failed=False
 for lock in locks:
  if lock=="Cargo.lock":p=run(["cargo","tree","--manifest-path",str(ROOT/"Cargo.toml"),"--workspace","--locked","--depth","0"],check=False)
  elif lock=="crates/gitrun-setup/src/runner-bootstrap.lock":
   with tempfile.TemporaryDirectory(prefix="gitrun-bootstrap-lock-") as d:
    tmp=Path(d);(tmp/"crates").mkdir()
    (tmp/"Cargo.toml").write_text('[workspace]\nresolver = "2"\nmembers = ["crates/gitrun-core", "crates/gitrun-exe", "crates/gitrun-gsr", "crates/gitrun-platform"]\n',encoding="utf-8")
    shutil.copy2(ROOT/lock,tmp/"Cargo.lock")
    for crate in ("gitrun-core","gitrun-exe","gitrun-gsr","gitrun-platform"):shutil.copytree(ROOT/"crates"/crate,tmp/"crates"/crate)
    p=run(["cargo","tree","--manifest-path",str(tmp/"Cargo.toml"),"--workspace","--locked","--depth","0"],check=False)
  else:print(f"::error::Unvalidated Cargo lockfile discovered: {lock}");failed=True;continue
  failed|=p.returncode!=0
 if failed:raise SystemExit(1)
CMDS={"install-yaml-parser":install_yaml_parser,"set-version":set_version,"restore-canonical":restore_canonical,"start-clock":start_clock,"verify-variables":verify_variables,"detect":detect,"configure-rust":configure_rust,"install-rust":install_rust,"validate-cargo-lockfiles":validate_cargo_lockfiles}
if __name__=="__main__":
 if len(sys.argv)!=2 or sys.argv[1] not in CMDS:raise SystemExit("usage: ci-workflow.py "+"|".join(CMDS))
 CMDS[sys.argv[1]]()
