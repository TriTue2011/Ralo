//! Cache theo phiên: sự kiện đến sớm vẫn có sau phản hồi upload.
use std::{collections::{HashMap,HashSet},sync::Mutex,time::{Duration,Instant}};
use tokio::sync::watch;
use serde_json::Value;
use super::cursor::text;

struct State {done:HashMap<String,(Instant,String)>,seen_ids:HashSet<String>,closed:bool}
pub struct FileAsync {state:Mutex<State>,changed:watch::Sender<u64>}
impl Default for FileAsync {
    fn default()->Self {Self {state:Mutex::new(State {done:HashMap::new(),seen_ids:HashSet::new(),closed:false}),changed:watch::channel(0).0}}
}
impl FileAsync {
    pub fn handle(&self,batch:&Value)->usize{
        let mut fresh = 0;
        for item in batch["controls"].as_array().into_iter().flatten(){
            let content=&item["content"];if content["act_type"]!="file_done"{continue;}
            let id=text(&content["fileId"]);let data=crate::ingress::parsed(&content["data"]);
            let Some(url)=data["url"].as_str().filter(|u|!u.is_empty()&&u.len()<=4096)else{continue;};
            if id.is_empty()||id.len()>256{continue;}
            let mut state=self.state.lock().unwrap();if state.closed{return fresh;}
            state.done.retain(|_,(at,_)|at.elapsed()<Duration::from_secs(300));
            // Một file_done phát lại vẫn có thể cấp URL, nhưng không phải bằng chứng mới.
            fresh += state.seen_ids.insert(id.clone()) as usize;
            if !state.done.contains_key(&id) {
                if state.done.len()>=512 {
                    if let Some(old)=state.done.iter().min_by_key(|(_,v)|v.0).map(|(k,_)|k.clone()){state.done.remove(&old);}
                }
            }
            state.done.insert(id,(Instant::now(),url.into()));
            self.changed.send_modify(|n|*n=n.wrapping_add(1));
        }
        fresh
    }
    pub fn close(&self){self.state.lock().unwrap().closed=true;self.changed.send_modify(|n|*n=n.wrapping_add(1));}
    pub async fn wait(&self,id:&str,started:Instant,timeout:Duration)->Result<String,super::chat::Error>{
        // Đăng ký trước khi đọc cache để không mất tín hiệu đánh thức.
        let mut changes=self.changed.subscribe();
        tokio::time::timeout(timeout,async {
            loop {
                {
                    let state=self.state.lock().unwrap();if state.closed{return Err(super::chat::Error::LoggedOut);}
                    if let Some((_,url))=state.done.get(id).filter(|(at,_)|*at>=started){return Ok(url.clone());}
                }
                changes.changed().await.map_err(|_|super::chat::Error::LoggedOut)?;
            }
        }).await.map_err(|_|super::chat::Error::Protocol("het_thoi_gian_cho_file_done"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(id:&str)->Value {serde_json::json!({"controls":[{"content":{"act_type":"file_done","fileId":id,"data":"{\"url\":\"https://files.zdn.vn/fake\"}"}}]})}

    #[tokio::test]
    async fn replay_after_url_expiry_is_not_fresh() {
        let registry = FileAsync::default();
        assert_eq!(registry.handle(&event("old")), 1);
        registry.state.lock().unwrap().done.get_mut("old").unwrap().0 =
            Instant::now() - Duration::from_secs(301);
        assert_eq!(registry.handle(&event("new")), 1);
        assert!(!registry.state.lock().unwrap().done.contains_key("old"));

        let started = Instant::now();
        assert_eq!(registry.handle(&event("old")), 0);
        assert!(registry.wait("old", started, Duration::from_millis(20)).await.is_ok());
    }

    #[tokio::test]
    async fn early_late_wrong_id_timeout_and_close(){
        let registry=std::sync::Arc::new(FileAsync::default());let started=Instant::now();
        registry.handle(&event("early"));assert!(registry.wait("early",started,Duration::from_millis(20)).await.is_ok());
        assert!(registry.wait("wrong",started,Duration::from_millis(10)).await.is_err());
        let task={let registry=registry.clone();tokio::spawn(async move {registry.wait("late",started,Duration::from_secs(1)).await})};
        tokio::task::yield_now().await;registry.handle(&event("late"));assert!(task.await.unwrap().is_ok());
        assert!(registry.wait("early",Instant::now(),Duration::from_millis(10)).await.is_err());
        registry.close();assert!(matches!(registry.wait("early",started,Duration::from_secs(1)).await,Err(super::super::chat::Error::LoggedOut)));
    }
}
