//! Quota-backed runner-home provisioning for Linux hosts.
use std::{path::{Path,PathBuf},process::Command};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Backend { Xfs, Btrfs }

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Status { pub filesystem:String, pub supported:bool, pub quota_enabled:bool, pub xfs_quota_tool:bool, pub btrfs_tool:bool, pub detail:String }

fn output(program:&str,args:&[&str])->Result<String,String>{
 let out=Command::new(program).args(args).output().map_err(|e|format!("start {program}: {e}"))?;
 if !out.status.success(){return Err(format!("{program} failed: {}",String::from_utf8_lossy(&out.stderr).trim()));}
 Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
pub fn parse_size(raw:&str)->Result<u64,String>{
 let s=raw.trim(); if s.is_empty() || s!=raw{return Err("size must not be empty or padded".into());}
 let split=s.find(|c:char|!c.is_ascii_digit()).unwrap_or(s.len());
 let n:u64=s[..split].parse().map_err(|_|"invalid runner-home size")?;
 let factor=match s[split..].to_ascii_lowercase().as_str(){""|"b"=>1,"k"|"kb"|"kib"=>1024,"m"|"mb"|"mib"=>1024u64.pow(2),"g"|"gb"|"gib"=>1024u64.pow(3),"t"|"tb"|"tib"=>1024u64.pow(4),_=>return Err("unsupported runner-home size suffix".into())};
 n.checked_mul(factor).filter(|v|*v>0).ok_or_else(||"runner-home size overflows or is zero".into())
}
fn safe_name(name:&str)->Result<String,String>{
 if name.is_empty() || name=="." || name==".." || name.len()>120 || !name.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-".contains(&b)){return Err("runner storage name contains unsupported characters".into());}
 Ok(name.to_owned())
}
fn mountpoint(path:&Path)->Result<PathBuf,String>{
 let raw=output("findmnt",&["-n","-o","TARGET","--target",path.to_str().ok_or("non-UTF8 storage path")?])?;
 let p=PathBuf::from(raw); if !p.is_absolute(){return Err("filesystem mountpoint is not absolute".into());} Ok(p)
}
fn command_exists(program:&str)->bool{
 Command::new("sh").args(["-c","command -v \"$1\" >/dev/null 2>&1","sh",program]).status().is_ok_and(|s|s.success())
}
pub fn inspect(root:&Path)->Status{
 let target=root.ancestors().find(|candidate|candidate.exists()).unwrap_or(Path::new("/"));
 let target_s=target.to_str().unwrap_or("/");
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",target_s]).unwrap_or_else(|e|format!("unknown ({e})"));
 let xfs_quota_tool=command_exists("xfs_quota");
 let btrfs_tool=command_exists("btrfs");
 let quota_enabled=match fs.as_str(){
  "xfs" if xfs_quota_tool=>output("xfs_quota",&["-x","-c","state -p",target_s]).is_ok_and(|report|{
   let lower=report.to_ascii_lowercase();lower.contains("accounting: on")&&lower.contains("enforcement: on")
  }),
  "btrfs" if btrfs_tool=>output("btrfs",&["quota","status",target_s]).is_ok_and(|report|report.to_ascii_lowercase().contains("status: on")),
  _=>false,
 };
 let supported=matches!(fs.as_str(),"xfs"|"btrfs")&&quota_enabled;
 let detail=match fs.as_str(){
  "xfs" if !xfs_quota_tool=>"XFS detected, but xfs_quota is unavailable".into(),
  "xfs" if !quota_enabled=>"XFS project quota accounting/enforcement is not enabled on the storage filesystem".into(),
  "btrfs" if !btrfs_tool=>"Btrfs detected, but btrfs-progs is unavailable".into(),
  "btrfs" if !quota_enabled=>"Btrfs qgroup quotas are not enabled on the storage filesystem".into(),
  "xfs"|"btrfs"=>"Filesystem, quota tooling and filesystem-wide enforcement are available; each runner limit is verified at provisioning".into(),
  _=>format!("XFS or Btrfs is required; detected {fs}")
 };
 Status{filesystem:fs,supported,quota_enabled,xfs_quota_tool,btrfs_tool,detail}
}

pub fn provision(backend:Backend,root:&Path,name:&str,size:&str)->Result<PathBuf,String>{
 if !cfg!(target_os="linux"){return Err("quota-backed runner homes require Linux".into());}
 let name=safe_name(name)?; let bytes=parse_size(size)?;
 std::fs::create_dir_all(root).map_err(|e|format!("create storage root: {e}"))?;
 let root_meta=std::fs::symlink_metadata(root).map_err(|e|e.to_string())?;
 if !root_meta.is_dir()||root_meta.file_type().is_symlink(){return Err("runner storage root must be a real directory".into());}
 output("chown",&["0:0",root.to_str().ok_or("non-UTF8 storage root")?])?;
 output("chmod",&["0700",root.to_str().ok_or("non-UTF8 storage root")?])?;
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",root.to_str().ok_or("non-UTF8 storage root")?])?;
 let expected=match backend{Backend::Xfs=>"xfs",Backend::Btrfs=>"btrfs"};
 if fs!=expected{return Err(format!("requested {expected} runner-home quota but storage root is on {fs}"));}
 let path=root.join(&name);
 if std::fs::symlink_metadata(&path).is_ok(){return Err("runner storage path already exists; refusing to reuse unverified quota state".into());}
 match backend{
  Backend::Btrfs=>{
   output("btrfs",&["subvolume","create",path.to_str().ok_or("non-UTF8 runner path")?])?;
   let setup=(||{
    let root_s=root.to_str().ok_or("non-UTF8 root")?;
    let path_s=path.to_str().ok_or("non-UTF8 runner path")?;
    if let Err(enable_error)=output("btrfs",&["quota","enable",root_s]) {
     let already_enabled=output("btrfs",&["quota","status",root_s]).is_ok_and(|status|status.to_ascii_lowercase().contains("status: on"));
     if !already_enabled{return Err(format!("enable Btrfs qgroup quotas: {enable_error}"));}
    }
    let subvol_id=output("btrfs",&["inspect-internal","rootid",path_s])?.trim().parse::<u64>().map_err(|_|"invalid Btrfs subvolume ID")?;
    let qgroup=format!("1/{}",qgroup_id(&name));
    let existing=output("btrfs",&["qgroup","show","--raw",root_s])?;
    if existing.lines().any(|line|line.split_whitespace().next()==Some(qgroup.as_str())){return Err("Btrfs qgroup ID collision; refusing to reuse existing accounting group".into());}
    output("btrfs",&["qgroup","create",&qgroup,root_s])?;
    output("btrfs",&["qgroup","assign",&format!("0/{subvol_id}"),&qgroup,root_s])?;
    output("btrfs",&["qgroup","limit",&bytes.to_string(),&qgroup,root_s])?;
    let show=output("btrfs",&["qgroup","show","--raw","-r",root_s])?;
    let row=show.lines().find(|line|line.split_whitespace().next()==Some(qgroup.as_str())).ok_or("Btrfs qgroup missing from accounting report")?;
    let fields:Vec<&str>=row.split_whitespace().collect();
    if fields.get(3).and_then(|v|v.parse::<u64>().ok())!=Some(bytes){return Err("Btrfs hard referenced-byte quota does not match the requested limit".into());}
    Ok(())})();
   if let Err(e)=setup{let qgroup=format!("1/{}",qgroup_id(&name));let _=Command::new("btrfs").args(["subvolume","delete",path.to_str().unwrap_or("")]).status();let _=Command::new("btrfs").args(["qgroup","destroy",&qgroup,root.to_str().unwrap_or("")]).status();return Err(e);}
  },
  Backend::Xfs=>{
   let id=qgroup_id(&name);
   let project=format!("gitrun-{id}");
   let root_mount=mountpoint(root)?;
   let mount_s=root_mount.to_str().ok_or("non-UTF8 XFS mountpoint")?;
   let path_s=path.to_str().ok_or("non-UTF8 runner path")?;
   let projects=Path::new("/etc/projects"); let projids=Path::new("/etc/projid");
   let project_line=format!("{id}:{path_s}");
   let projid_line=format!("{project}:{id}");
   let quota_state=output("xfs_quota",&["-x","-c","state -p",mount_s])?;
   let quota_state=quota_state.to_ascii_lowercase();
   if !quota_state.contains("accounting: on")||!quota_state.contains("enforcement: on"){return Err("XFS project quota accounting and enforcement must be enabled on the storage filesystem".into());}
   std::fs::create_dir(&path).map_err(|e|format!("create XFS runner directory: {e}"))?;
   if let Err(error)=append_registry(projects,&project_line){let _=std::fs::remove_dir(&path);return Err(error);}
   if let Err(error)=append_registry(projids,&projid_line){let _=remove_registry_entry(projects,&format!("{id}:"));let _=std::fs::remove_dir(&path);return Err(error);}
   let setup=(||{
    output("xfs_quota",&["-x","-c",&format!("project -s {project}"),"-c",&format!("limit -p bhard={bytes} {project}"),mount_s])?;
    let report=output("xfs_quota",&["-x","-c","report -p -n -b",mount_s])?;
    let id_text=id.to_string();
    let row=report.lines().find(|line|line.split_whitespace().next()==Some(id_text.as_str())).ok_or("XFS project is absent from quota report")?;
    let fields:Vec<&str>=row.split_whitespace().collect();
    let hard_kib=fields.get(3).ok_or("XFS quota report omitted the hard block limit")?.parse::<u64>().map_err(|_|"XFS hard quota report is not numeric")?;
    if hard_kib.checked_mul(1024)!=Some(bytes){return Err("XFS hard quota does not match the requested byte limit".into());}
    Ok(())
   })();
   if let Err(error)=setup{
    let _=output("xfs_quota",&["-x","-c",&format!("project -C {project}"),mount_s]);
    let _=remove_registry_entry(projects,&format!("{id}:"));
    let _=remove_registry_entry(projids,&format!("{project}:"));
    let _=std::fs::remove_dir(&path);
    return Err(error);
   }
  }
 }
 if let Err(error)=output("chown",&["1000:1000",path.to_str().ok_or("non-UTF8 runner path")?])
  .and_then(|_|output("chmod",&["0700",path.to_str().ok_or("non-UTF8 runner path")?]).map(|_|())) {
  let rollback=cleanup(backend,&path);
  return Err(match rollback {Ok(())=>format!("set runner-home ownership/permissions: {error}"),Err(cleanup_error)=>format!("set runner-home ownership/permissions: {error}; rollback failed: {cleanup_error}")});
 }
 Ok(path)
}
fn with_registry_lock<T>(f:impl FnOnce()->Result<T,String>)->Result<T,String>{
 #[cfg(target_os="linux")] {
  use std::os::fd::AsRawFd;
  std::fs::create_dir_all("/run/lock").map_err(|e|e.to_string())?;
  let lock=std::fs::OpenOptions::new().create(true).read(true).write(true).open("/run/lock/gitrun-xfs-project-registry.lock").map_err(|e|e.to_string())?;
  if unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX)}!=0{return Err(format!("lock XFS registry: {}",std::io::Error::last_os_error()));}
  let result=f();unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_UN);}result
 }
 #[cfg(not(target_os="linux"))] { f() }
}
fn append_registry(path:&Path,line:&str)->Result<(),String>{
 with_registry_lock(||{
  use std::io::Write;
  let contents=std::fs::read_to_string(path).unwrap_or_default();
  let key=line.split_once(':').map(|(k,_)|k).unwrap_or(line);
  if let Some(existing)=contents.lines().find(|v|v.split_once(':').map(|(k,_)|k)==Some(key)){
   if existing==line{return Ok(());}return Err(format!("XFS project registry collision for {key}"));
  }
  let value=line.split_once(':').map(|(_,v)|v).unwrap_or("");
  if contents.lines().any(|v|v.split_once(':').is_some_and(|(_,existing_value)|existing_value==value)&&v!=line){
   return Err(format!("XFS project registry value collision for {value}"));
  }
  let mut file=std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e|format!("open {}: {e}",path.display()))?;
  writeln!(file,"{line}").map_err(|e|format!("update {}: {e}",path.display()))?;file.sync_all().map_err(|e|e.to_string())
 })
}
fn remove_registry_entry(path:&Path,prefix:&str)->Result<(),String>{
 with_registry_lock(||{
  let contents=std::fs::read_to_string(path).unwrap_or_default();
  let filtered=contents.lines().filter(|line|!line.starts_with(prefix)).collect::<Vec<_>>().join("\n");
  std::fs::write(path,if filtered.is_empty(){String::new()}else{format!("{filtered}\n")}).map_err(|e|format!("update {}: {e}",path.display()))
 })
}

fn qgroup_id(name:&str)->u32{let mut h=2166136261u32;for b in name.bytes(){h^=u32::from(b);h=h.wrapping_mul(16777619);} (h&0x7fff_ffff).max(1)}
pub fn cleanup(backend:Backend,path:&Path)->Result<(),String>{
 let meta=std::fs::symlink_metadata(path).map_err(|e|format!("inspect runner storage: {e}"))?;
 if meta.file_type().is_symlink()||!meta.is_dir(){return Err("refusing to clean non-directory runner storage".into());}
 let name=safe_name(path.file_name().and_then(|v|v.to_str()).ok_or("invalid runner storage name")?)?;
 let root=path.parent().ok_or("runner storage path has no parent")?.canonicalize().map_err(|e|e.to_string())?;
 let canonical=path.canonicalize().map_err(|e|e.to_string())?;
 if canonical.parent()!=Some(root.as_path()){return Err("runner storage path escaped its managed root".into());}
 match backend{
  Backend::Btrfs=>{
   let root_s=root.to_str().ok_or("non-UTF8 root")?;let path_s=canonical.to_str().ok_or("non-UTF8 runner path")?;
   let subvol=output("btrfs",&["inspect-internal","rootid",path_s])?.parse::<u64>().map_err(|_|"invalid Btrfs subvolume ID")?;
   let qgroup=format!("1/{}",qgroup_id(&name));
   let _=output("btrfs",&["qgroup","remove",&format!("0/{subvol}"),&qgroup,root_s]);
   output("btrfs",&["subvolume","delete",path_s])?;
   let _=output("btrfs",&["qgroup","destroy",&qgroup,root_s]);
  },
  Backend::Xfs=>{
   let id=qgroup_id(&name);let project=format!("gitrun-{id}");
   let mount=mountpoint(&root)?;let mount_s=mount.to_str().ok_or("non-UTF8 XFS mountpoint")?;
   let _=output("xfs_quota",&["-x","-c",&format!("project -C {project}"),mount_s]);
   std::fs::remove_dir_all(&canonical).map_err(|e|format!("remove XFS runner home: {e}"))?;
   remove_registry_entry(Path::new("/etc/projects"),&format!("{id}:"))?;
   remove_registry_entry(Path::new("/etc/projid"),&format!("{project}:"))?;
  }
 }
 Ok(())
}
pub fn cleanup_orphans(root:&Path,live_names:&std::collections::HashSet<String>)->Result<usize,String>{
 if !cfg!(target_os="linux"){return Ok(0);}
 if !root.exists(){return Ok(0);}
 let meta=std::fs::symlink_metadata(root).map_err(|e|e.to_string())?;
 if meta.file_type().is_symlink()||!meta.is_dir(){return Err("runner storage root must be a real directory".into());}
 let root=root.canonicalize().map_err(|e|format!("canonicalize runner storage root: {e}"))?;
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",root.to_str().ok_or("non-UTF8 root")?])?;
 let backend=match fs.as_str(){"xfs"=>Backend::Xfs,"btrfs"=>Backend::Btrfs,_=>return Err(format!("refusing orphan cleanup on unsupported filesystem {fs}"))};
 let entries=std::fs::read_dir(&root).map_err(|e|format!("read runner storage root: {e}"))?;
 let mut removed=0usize;
 for entry in entries {
  let entry=entry.map_err(|e|format!("read runner storage entry: {e}"))?;
  let file_type=entry.file_type().map_err(|e|e.to_string())?;
  if !file_type.is_dir() || file_type.is_symlink(){continue;}
  let Some(name)=entry.file_name().to_str().map(str::to_owned) else {continue;};
  let Ok(name)=safe_name(&name) else {continue;};
  if live_names.contains(&name){continue;}
  cleanup(backend,&entry.path()).map_err(|e|format!("cleanup orphaned runner-home {name}: {e}"))?;
  removed+=1;
 }
 Ok(removed)
}

pub fn cleanup_registered(root:&Path,name:&str)->Result<(),String>{
 let name=safe_name(name)?;
 if !root.exists(){return Ok(());}
 let meta=std::fs::symlink_metadata(root).map_err(|e|e.to_string())?;
 if meta.file_type().is_symlink()||!meta.is_dir(){return Err("runner storage root must be a real directory".into());}
 let root=root.canonicalize().map_err(|e|format!("canonicalize runner storage root: {e}"))?;
 let path=root.join(&name);
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",root.to_str().ok_or("non-UTF8 root")?])?;
 let backend=match fs.as_str(){"xfs"=>Backend::Xfs,"btrfs"=>Backend::Btrfs,_=>return Err(format!("refusing cleanup on unexpected filesystem {fs}"))};
 if !path.exists(){
  match backend{
   Backend::Xfs=>{
    let id=qgroup_id(&name);let project=format!("gitrun-{id}");
    if let Ok(mount)=mountpoint(&root){if let Some(mount_s)=mount.to_str(){let _=output("xfs_quota",&["-x","-c",&format!("project -C {project}"),mount_s]);}}
    remove_registry_entry(Path::new("/etc/projects"),&format!("{id}:"))?;
    remove_registry_entry(Path::new("/etc/projid"),&format!("{project}:"))?;
   },
   Backend::Btrfs=>{
    let qgroup=format!("1/{}",qgroup_id(&name));
    let _=output("btrfs",&["qgroup","destroy",&qgroup,root.to_str().ok_or("non-UTF8 root")?]);
   }
  }
  return Ok(());
 }
 cleanup(backend,&path)
}

#[cfg(test)] mod tests{
 use super::*;
 #[test] fn parses_binary_sizes(){assert_eq!(parse_size("8g").unwrap(),8*1024u64.pow(3));assert_eq!(parse_size("512m").unwrap(),512*1024*1024);}
 #[test] fn rejects_ambiguous_sizes(){for s in [""," 8g","0g","-1g","1gbx","18446744073709551615g"]{assert!(parse_size(s).is_err(),"{s}");}}
 #[test] fn validates_runner_storage_names(){assert!(safe_name("gitrun-runner_123").is_ok());for s in ["../escape","a/b","", "a b"]{assert!(safe_name(s).is_err());}}
}
