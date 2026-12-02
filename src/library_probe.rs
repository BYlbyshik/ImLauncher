//! Read-only library diagnostics; never starts network services or rewrites game data.
use std::{fs,path::Path};
use sha2::{Digest,Sha256};
pub fn run(root:&Path,output:&Path)->Result<(),Box<dyn std::error::Error>>{
 let paths=crate::core::paths::AppPaths::at(root.to_path_buf());
 let fingerprint=||->std::io::Result<std::collections::BTreeMap<String,String>>{
  let mut result=std::collections::BTreeMap::new();if !paths.instances.exists(){return Ok(result)}
  for entry in fs::read_dir(&paths.instances)?{let file=entry?.path().join("instance.json");if let Ok(data)=fs::read(&file){result.insert(file.to_string_lossy().into(),hex::encode(Sha256::digest(data)));}}
  Ok(result)
 };
 let before=fingerprint()?;let report=crate::core::config::read_instances_report(&paths)?;let after=fingerprint()?;
 let result=serde_json::json!({"count":report.instances.len(),"issues":report.issues,"metadata_unchanged":before==after,"instances":report.instances.iter().map(|i|serde_json::json!({"id":i.id,"name":i.name,"minecraft":i.minecraft_version,"loader":i.loader.label()})).collect::<Vec<_>>()});
 crate::core::files::atomic_write(output,&serde_json::to_vec_pretty(&result)?)?;Ok(())
}
