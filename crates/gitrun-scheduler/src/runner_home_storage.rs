//! Quota-backed runner-home provisioning for Linux hosts.
use std::{path::{Path,PathBuf},process::Command};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Backend { Xfs, Btrfs }

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Status { pub filesystem:String, pub supported:bool, pub xfs_quota_tool:bool, pub btrfs_tool:bool, pub detail:String }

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
 if name.is_empty() || name.len()>120 || !name.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-".contains(&b)){return Err("runner storage name contains unsupported characters".into());}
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
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",root.to_str().unwrap_or("/var/lib/gitrun")]).unwrap_or_else(|e|format!("unknown ({e})"));
 let xfs_quota_tool=command_exists("xfs_quota");
 let btrfs_tool=command_exists("btrfs");
 let supported=match fs.as_str(){"xfs"=>xfs_quota_tool,"btrfs"=>btrfs_tool,_=>false};
 let detail=match fs.as_str(){
  "xfs" if !xfs_quota_tool=>"XFS detected, but xfs_quota is unavailable".into(),
  "btrfs" if !btrfs_tool=>"Btrfs detected, but btrfs-progs is unavailable".into(),
  "xfs"|"btrfs"=>"Filesystem and quota utility detected; per-runner enforcement is verified during provisioning".into(),
  _=>format!("XFS or Btrfs is required; detected {fs}")
 };
 Status{filesystem:fs,supported,xfs_quota_tool,btrfs_tool,detail}
}
pub fn provision(backend:Backend,root:&Path,name:&str,size:&str)->Result<PathBuf,String>{
 if !cfg!(target_os="linux"){return Err("quota-backed runner homes require Linux".into());}
 let name=safe_name(name)?; let bytes=parse_size(size)?;
 std::fs::create_dir_all(root).map_err(|e|format!("create storage root: {e}"))?;
 let root_meta=std::fs::symlink_metadata(root).map_err(|e|e.to_string())?;
 if !root_meta.is_dir()||root_meta.file_type().is_symlink(){return Err("runner storage root must be a real directory".into());}
 let fs=output("findmnt",&["-n","-o","FSTYPE","--target",root.to_str().ok_or("non-UTF8 storage root")?])?;
 let expected=match backend{Backend::Xfs=>"xfs",Backend::Btrfs=>"btrfs"};
 if fs!=expected{return Err(format!("requested {expected} runner-home quota but storage root is on {fs}"));}
 let path=root.join(&name);
 if std::fs::symlink_metadata(&path).is_ok(){return Err("runner storage path already exists; refusing to reuse unverified quota state".into());}
 match backend{
  Backend::Btrfs=>{
   output("btrfs",&["subvolume","create",path.to_str().ok_or("non-UTF8 runner path")?])?;
   let setup=(||{output("btrfs",&["quota","enable",root.to_str().ok_or("non-UTF8 root")?])?;output("btrfs",&["qgroup","create",&format!("1/{}",qgroup_id(&name)),path.to_str().ok_or("non-UTF8 runner path")?])?;output("btrfs",&["qgroup","limit",&bytes.to_string(),&format!("1/{}",qgroup_id(&name)),path.to_str().ok_or("non-UTF8 runner path")?])?;let show=output("btrfs",&["qgroup","show","--raw",path.to_str().ok_or("non-UTF8 runner path")?])?;if !show.contains(&format!("1/{}",qgroup_id(&name))){return Err("Btrfs qgroup limit could not be verified".into());}Ok(())})();
   if let Err(e)=setup{let _=Command::new("btrfs").args(["subvolume","delete",path.to_str().unwrap_or("")]).status();return Err(e);}
  },
  Backend::Xfs=>{
   std::fs::create_dir(&path).map_err(|e|format!("create XFS runner directory: {e}"))?;
   let id=qgroup_id(&name);
   let project=format!("gitrun-{id}");
   let root_mount=mountpoint(root)?;
   let path_s=path.to_str().ok_or("non-UTF8 runner path")?;
   // xfs_quota project setup reads /etc/projects and /etc/projid; never
   // silently claim quota enforcement if the host has not configured it.
   let projects=Path::new("/etc/projects"); let projids=Path::new("/etc/projid");
   let project_line=format!("{id}:{path_s}");
   let projid_line=format!("{project}:{id}");
   append_registry(projects,&project_line)?; append_registry(projids,&projid_line)?;
   let mount_s=root_mount.to_str().ok_or("non-UTF8 XFS mountpoint")?;
   let setup=(||{output("xfs_quota",&["-x","-c",&format!("project -s {project}"),"-c",&format!("limit -p bhard={bytes} {project}"),mount_s])?;let report=output("xfs_quota",&["-x","-c",&format!("quota -p {project}"),mount_s])?;if !report.contains(&bytes.to_string()) && !report.contains(&format!("{}K",bytes/1024)){return Err("XFS project quota limit could not be verified from quota report".into());}Ok(())})();
   if let Err(e)=setup{let _=std::fs::remove_dir(&path);return Err(e);}
  }
 }
 Ok(path)
}
fn append_registry(path:&Path,line:&str)->Result<(),String>{
 use std::io::Write;
 let mut f=std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e|format!("open {}: {e}",path.display()))?;
 writeln!(f,"{line}").map_err(|e|format!("update {}: {e}",path.display()))?;f.sync_all().map_err(|e|e.to_string())
}
fn qgroup_id(name:&str)->u32{let mut h=2166136261u32;for b in name.bytes(){h^=u32::from(b);h=h.wrapping_mul(16777619);} (h&0x7fff_ffff).max(1)}
pub fn cleanup(backend:Backend,path:&Path)->Result<(),String>{
 let meta=std::fs::symlink_metadata(path).map_err(|e|format!("inspect runner storage: {e}"))?;
 if meta.file_type().is_symlink()||!meta.is_dir(){return Err("refusing to clean non-directory runner storage".into());}
 match backend{Backend::Btrfs=>{output("btrfs",&["subvolume","delete",path.to_str().ok_or("non-UTF8 runner path")?])?;},Backend::Xfs=>{std::fs::remove_dir_all(path).map_err(|e|format!("remove XFS runner home: {e}"))?;}}
 Ok(())
}
#[cfg(test)] mod tests{
 use super::*;
 #[test] fn parses_binary_sizes(){assert_eq!(parse_size("8g").unwrap(),8*1024u64.pow(3));assert_eq!(parse_size("512m").unwrap(),512*1024*1024);}
 #[test] fn rejects_ambiguous_sizes(){for s in [""," 8g","0g","-1g","1gbx","18446744073709551615g"]{assert!(parse_size(s).is_err(),"{s}");}}
 #[test] fn validates_runner_storage_names(){assert!(safe_name("gitrun-runner_123").is_ok());for s in ["../escape","a/b","", "a b"]{assert!(safe_name(s).is_err());}}
}
