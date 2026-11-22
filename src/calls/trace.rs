use std::{collections::HashMap, fs, path::{Path,PathBuf}, sync::Mutex, time::{Instant,SystemTime,UNIX_EPOCH}};

use serde_json::{Value,json};

use crate::{calls::{CallEntry,CallStore},storage};

const MAX_BYTES:usize=6*1024*1024;
const KEEP_GOOD:usize=3;
const KEEP_BAD:usize=30;

pub struct CallTrace { root:PathBuf, started:Mutex<HashMap<u32,(Instant,bool)>>,keep:usize,keep_bad:usize,max:usize }

impl CallTrace {
    pub fn new(data_dir:&Path)->Self {
        let value=|name:&str,default:usize|std::env::var(name).ok().and_then(|s|s.parse().ok()).unwrap_or(default);
        Self {root:data_dir.join("calltrace"),started:Mutex::new(HashMap::new()),keep:value("ZALO_PC_CALLTRACE_KEEP",KEEP_GOOD),keep_bad:value("ZALO_PC_CALLTRACE_KEEP_BAD",KEEP_BAD),max:value("ZALO_PC_CALLTRACE_MAX_KB",MAX_BYTES/1024).min(MAX_BYTES/1024)*1024}
    }

    pub fn record(&self,entry:&CallEntry,event:&str){
        let Ok(call_id)=entry.call_id.parse::<u32>() else{return};
        if self.keep==0{return;}
        let event=match event{"incoming"|"sent"|"answered"|"ended"|"error"|"warning"=>event,_=>"update"};
        if storage::private_dir(&self.root).is_err(){return;}
        let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut started=self.started.lock().unwrap();
        let state=started.entry(call_id).or_insert_with(||(Instant::now(),false));
        state.1=matches!(entry.status.as_str(),"ended"|"error");let t=state.0.elapsed().as_secs_f64();
        let day=now.as_secs()%86400;let millis=now.subsec_millis();
        let line=format!("{:02}:{:02}:{:02}.{:03} +{t:.3}s call call_id={call_id} status={} event={}{}\n",
            day/3600,day/60%60,day%60,millis,entry.status,event,
            if entry.detail.is_empty(){String::new()}else{format!(" reason={}",safe_reason(&entry.detail))});
        let path=self.root.join(format!("{call_id}.log"));
        let mut old=fs::read(&path).unwrap_or_default();
        if old.len()+line.len()<=self.max {old.extend_from_slice(line.as_bytes());}
        if storage::write_private_atomic(&path,&old).is_err(){return;}
        if is_bad(entry)||event=="warning" {
            let reason=safe_reason(&entry.detail);
            let _=storage::write_private_atomic(&self.root.join(format!("{call_id}.loi")),format!("{reason}\n").as_bytes());
        }
        let active=started.iter().filter(|(_,(_,done))|!done).map(|(id,_)|*id).collect::<Vec<_>>();
        self.prune(&active);
        started.retain(|id,(_,done)|!*done||self.root.join(format!("{id}.log")).exists());
    }

    pub fn list(&self,store:&CallStore)->Value {
        let active=store.snapshot()["active"]["call_id"].as_str().map(str::to_owned);
        let mut records=Vec::new();
        let Ok(entries)=fs::read_dir(&self.root) else{return json!([])};
        for item in entries.flatten(){
            let path=item.path();let Some(stem)=path.file_stem().and_then(|name|name.to_str())else{continue;};
            if path.extension().and_then(|ext|ext.to_str())!=Some("log")||stem.parse::<u32>().is_err(){continue;}
            let Ok(meta)=item.metadata() else{continue;};
            let bad=fs::read_to_string(self.root.join(format!("{stem}.loi"))).ok().map(|s|s.trim().to_owned());
            records.push(json!({"call_id":stem,"bytes":meta.len(),"modified":meta.modified().ok().and_then(|t|t.duration_since(UNIX_EPOCH).ok()).map(|d|d.as_secs()),
                "loi":bad,"live":active.as_deref()==Some(stem)}));
        }
        records.sort_by(|a,b|b["modified"].as_u64().cmp(&a["modified"].as_u64()));
        json!(records)
    }

    pub fn read(&self,call_id:&str)->Option<String>{
        if call_id.parse::<u32>().is_err(){return None;}
        fs::read_to_string(self.root.join(format!("{call_id}.log"))).ok()
    }

    fn prune(&self,active:&[u32]){
        let Ok(entries)=fs::read_dir(&self.root) else{return;};
        let mut logs:Vec<_>=entries.flatten().filter_map(|item|{
            let path=item.path();(path.extension().and_then(|e|e.to_str())==Some("log")&&path.file_stem().and_then(|s|s.to_str()).is_some_and(|s|s.parse::<u32>().is_ok()))
                .then(||(path,item.metadata().and_then(|m|m.modified()).unwrap_or(UNIX_EPOCH)))
        }).collect();
        logs.sort_by(|a,b|b.1.cmp(&a.1));
        let mut good=0;let mut bad=0;
        for (path,_) in logs {
            if path.file_stem().and_then(|s|s.to_str()).and_then(|s|s.parse().ok()).is_some_and(|id|active.contains(&id)){continue;}
            let is_bad=self.root.join(path.file_stem().unwrap()).with_extension("loi").exists();
            let count=if is_bad {&mut bad}else{&mut good};*count+=1;
            if *count>if is_bad{self.keep_bad}else{self.keep} {let _=fs::remove_file(&path);let _=fs::remove_file(path.with_extension("loi"));}
        }
    }
}

fn safe_reason(reason:&str)->String {
    match reason {"user_end"|"user_rejected"|"peer_ended"|"peer_declined"|"missed"|"busy_rejected"|"ring_timeout"|"dead_media"|"superseded_by_new_call"|"session_ended"|"server_rejected"=>reason,_=>"loi_tin_hieu"}.into()
}

fn is_bad(entry:&CallEntry)->bool {
    entry.status=="error"||entry.detail.contains("timeout")||entry.detail.contains("dead_media")||entry.detail.contains("fail")
}
