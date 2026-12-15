//! Account repository protocol v2: immutable, device-owned segments and content blobs.
use super::*;

pub(super) async fn password_check(cfg:&Config,d:&Drive,token:&str,temp:&Temp)->Result<()> {
    let files=d.list(token,&cfg.folder).await?;
    let checks:Vec<_>=files.iter().filter(|f|f["appProperties"]["kind"]=="account-key").collect();
    if checks.is_empty() {
        // Authenticate legacy archives before establishing the shared account verifier.
        if let Some(file)=files.iter().find(|f|f["appProperties"]["encrypted"]=="true") {
            let path=temp.path.join("legacy-key-proof");
            d.download(token,file["id"].as_str().ok_or("drive_id")?,&path).await?;
            let password=cfg.password.clone();
            tokio::task::spawn_blocking(move||unseal(fs::File::open(path).map_err(|_|"drive_io")?,io::sink(),&password)).await.map_err(|_|"drive_worker")??;
        } else if !files.is_empty() && !cfg.password.is_empty(){return Err("drive_password_or_integrity");}
        let path=temp.path.join("key-check");
        let out=path.clone();let password=cfg.password.clone();
        tokio::task::spawn_blocking(move|| {
            if password.is_empty(){fs::write(out,b"Ralo account key v2").map_err(|_|"drive_io")}
            else{seal(&b"Ralo account key v2"[..],fs::File::create(out).map_err(|_|"drive_io")?,&password)}
        }).await.map_err(|_|"drive_worker")??;
        d.upload(token,json!({"name":"ralo-account-key-v2","parents":[cfg.folder],"appProperties":{"kind":"account-key","encrypted":(!cfg.password.is_empty()).to_string()}}),&path).await?;
    } else {
        for (i,file) in checks.iter().enumerate(){
            let encrypted=file["appProperties"]["encrypted"]=="true";
            if encrypted==cfg.password.is_empty(){return Err("drive_password_or_integrity");}
            let path=temp.path.join(format!("check-{i}"));d.download(token,file["id"].as_str().ok_or("drive_id")?,&path).await?;
            let password=cfg.password.clone();
            tokio::task::spawn_blocking(move|| {
                let bytes=fs::read(path).map_err(|_|"drive_io")?;let mut plain=Vec::new();
                if encrypted{unseal(bytes.as_slice(),&mut plain,&password)?;}else{plain=bytes;}
                if plain!=b"Ralo account key v2"{return Err("drive_password_or_integrity");}Ok(())
            }).await.map_err(|_|"drive_worker")??;
        }
    }Ok(())
}

pub(super) async fn pull(store:&Arc<crate::store::Store>,cfg:&mut Config,d:&Drive,token:&str,temp:&Temp,selected:Option<&str>)->Result<()> {
    let files=d.list(token,&cfg.folder).await?;
    let empty=store.drive_empty().map_err(|_|"drive_database")?;
    if empty{cfg.readers.clear();}
    let selected=selected.and_then(|id|files.iter().find(|f|f["id"]==id));
    let mut segments:Vec<_>=files.iter().filter(|f| {
        let p=&f["appProperties"];
        p["segment"]=="2" && p["uid"]==store.uid() && (empty || selected.is_some() || p["device"]!=cfg.device_id)
        && selected.is_none_or(|s|p["device"]==s["appProperties"]["device"] && sequence(f)<=sequence(s))
    }).collect();
    segments.sort_by_key(|f|(f["appProperties"]["device"].as_str().unwrap_or(""),sequence(f)));
    if selected.is_none(){
        let mut bases=std::collections::BTreeMap::<String,u64>::new();
        for f in &segments{if f["appProperties"]["kind"]=="full"{let dev=f["appProperties"]["device"].as_str().unwrap_or("").to_owned();bases.insert(dev,sequence(f));}}
        segments.retain(|f|bases.get(f["appProperties"]["device"].as_str().unwrap_or("")).is_none_or(|seq|sequence(f)>=*seq));
    }
    cfg.pull_total=segments.len();cfg.pull_done=0;cfg.save(store.dir())?;
    for (i,file) in segments.iter().enumerate(){
        let p=&file["appProperties"];let device=p["device"].as_str().ok_or("drive_device")?;let seq=sequence(file);
        if selected.is_none() && cfg.readers.get(device).is_some_and(|last|*last>=seq){cfg.pull_done+=1;continue;}
        let source=temp.path.join(format!("segment-{i}"));let target=temp.path.join(format!("decoded-{i}"));
        d.download(token,file["id"].as_str().ok_or("drive_id")?,&source).await?;
        let pw=cfg.password.clone();let out=target.clone();let encrypted=p["encrypted"]=="true";
        tokio::task::spawn_blocking(move||unpack(&source,&out,&pw,encrypted)).await.map_err(|_|"drive_worker")??;
        if let Some(id)=p["manifest"].as_str(){
            let path=temp.path.join(format!("manifest-{i}"));d.download(token,id,&path).await?;
            if fs::metadata(&path).map_err(|_|"drive_io")?.len()>64*1024*1024{return Err("drive_manifest_size");}
            let bytes=fs::read(path).map_err(|_|"drive_io")?;let mut plain=Vec::new();
            if encrypted{unseal(bytes.as_slice(),&mut plain,&cfg.password)?;}else{plain=bytes;}
            let media:std::collections::BTreeMap<String,MediaEntry>=serde_json::from_slice(&plain).map_err(|_|"drive_manifest")?;
            merge_media(cfg,media);cfg.save(store.dir())?;
        }
        let st=store.clone();tokio::task::spawn_blocking(move||st.drive_merge(&target).map_err(|_|"drive_merge")).await.map_err(|_|"drive_worker")??;
        cfg.readers.insert(device.to_owned(),seq);cfg.pull_done+=1;cfg.save(store.dir())?;
    }Ok(())
}
fn sequence(v:&Value)->u64{v["appProperties"]["sequence"].as_str().and_then(|s|s.parse().ok()).unwrap_or(0)}
pub(super) fn fingerprint(path:&Path)->Result<String>{
    let m=fs::symlink_metadata(path).map_err(|_|"drive_io")?;
    Ok(format!("{}:{:?}",m.len(),m.modified().map_err(|_|"drive_io")?))
}
pub(super) fn touch(path:&Path)->Result<()> {
    fs::File::options().write(true).open(path).and_then(|f|f.set_times(fs::FileTimes::new().set_accessed(std::time::SystemTime::now()))).map_err(|_|"drive_io")
}
pub(super) fn evict(root:&Path,incoming:u64,limit:u64,keep:&str,allowed:&std::collections::BTreeMap<String,MediaEntry>)->Result<()> {
    if incoming>limit{return Err("drive_cache_file_too_large");}
    let mut entries=Vec::new();let mut total=incoming;
    for e in fs::read_dir(root).map_err(|_|"drive_io")? {
        let e=e.map_err(|_|"drive_io")?;let name=e.file_name().to_string_lossy().into_owned();
        let m=fs::symlink_metadata(e.path()).map_err(|_|"drive_io")?;
        if name!=keep && m.is_file() && !m.file_type().is_symlink() && valid_cache_key(&name){total+=m.len();if allowed.get(&name).is_some_and(|v|!v.id.is_empty() && fingerprint(&e.path()).is_ok_and(|f|f==v.fingerprint)){entries.push((m.accessed().map_err(|_|"drive_io")?,e.path(),m.len()));}}
    }
    entries.sort_by_key(|e|e.0);
    for (_,path,size) in entries{if total<=limit{break;}fs::remove_file(path).map_err(|_|"drive_io")?;total-=size;}
    if total>limit{return Err("drive_cache_unsynced_full");}
    Ok(())
}

// Fingerprints identify this machine's files, never a remote machine's mtime.
pub(super) fn merge_media(cfg:&mut Config,media:std::collections::BTreeMap<String,MediaEntry>) {
    for (key,mut entry) in media {
        entry.fingerprint=cfg.media.get(&key).filter(|local|local.id==entry.id && local.encrypted==entry.encrypted).map(|local|local.fingerprint.clone()).unwrap_or_default();
        cfg.media.insert(key,entry);
    }
}
pub(super) fn portable_media(cfg:&Config)->std::collections::BTreeMap<String,MediaEntry> {
    let mut media=cfg.media.clone();
    for entry in media.values_mut(){entry.fingerprint.clear();}
    media
}
