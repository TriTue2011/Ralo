//! Persistent 11303 fallback ladder, rewritten from Python answer_mode.py.
use std::{path::{Path,PathBuf},sync::Mutex};
use serde_json::{Value,json};

const LADDER:[(bool,bool);4]=[(true,true),(true,false),(false,true),(false,false)];
pub struct AnswerModes {path:PathBuf,gate:Mutex<()>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AnswerMode {pub step:Option<usize>,pub hold:bool,pub early:bool}
impl AnswerModes {
    pub fn new(dir:&Path)->Self {Self {path:dir.join("answer_mode.json"),gate:Mutex::new(())}}
    fn load(&self)->Value {
        let mut data=std::fs::read(&self.path).ok().and_then(|v|serde_json::from_slice::<Value>(&v).ok())
            .filter(Value::is_object).unwrap_or_else(||json!({}));
        for (key,default) in [("step",json!(0)),("bad_streak",json!(0)),("good_since_step",json!(0)),("stats",json!({}))] {
            if data.get(key).is_none(){data[key]=default;}
        }
        if data["step"].as_u64().is_none_or(|n|n>=4){data["step"]=json!(0);}
        if !data["stats"].is_object(){data["stats"]=json!({});}data
    }
    pub fn resolve(&self,hold:Option<&str>,early:Option<&str>)->AnswerMode {
        let _guard=self.gate.lock().unwrap();let step=self.load()["step"].as_u64().unwrap() as usize;
        AnswerMode {step:if hold.is_some()||early.is_some(){None}else{Some(step)},
            hold:hold.map_or(LADDER[step].0,|v|v=="1"),early:early.map_or(LADDER[step].1,|v|v=="1")}
    }
    /// Only -101 from answer/11303 counts as a bad result; media loss does not.
    pub fn record(&self,mode:AnswerMode,minus101:bool) {
        let _ = self.record_next(mode, minus101);
    }

    pub(crate) fn record_next(&self,mode:AnswerMode,minus101:bool)->Option<(usize,usize)> {
        let step=mode.step?;
        let _guard=self.gate.lock().unwrap();let mut data=self.load();let key=step.to_string();
        if !data["stats"][&key].is_object(){data["stats"][&key]=json!({"ok":0,"minus101":0});}
        let stat=if minus101{"minus101"}else{"ok"};
        data["stats"][&key][stat]=json!(data["stats"][&key][stat].as_u64().unwrap_or(0).saturating_add(1));
        if minus101 {
            data["bad_streak"]=json!(data["bad_streak"].as_u64().unwrap_or(0).saturating_add(1));data["good_since_step"]=json!(0);
            if data["step"]==step && data["bad_streak"].as_u64().unwrap_or(0)>=2 {data["step"]=json!((step+1)%4);data["bad_streak"]=json!(0);}
        }else{
            data["bad_streak"]=json!(0);
            if data["step"]==step&&step>0 {
                let good=data["good_since_step"].as_u64().unwrap_or(0).saturating_add(1);data["good_since_step"]=json!(good);
                if good>=8 {data["step"]=json!(0);data["good_since_step"]=json!(0);}
            }
        }
        let next_step = data["step"].as_u64().unwrap_or(step as u64) as usize;
        let _=crate::storage::write_private_atomic(&self.path,&serde_json::to_vec(&data).unwrap());
        Some((step, next_step))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_11303_failures_advance_restart_and_eight_successes_retry_top() {
        let root=crate::test_support::Fixture::new();let book=AnswerModes::new(&root.0);
        let top=book.resolve(None,None);assert_eq!(top,AnswerMode {step:Some(0),hold:true,early:true});
        book.record(top,true);assert_eq!(book.resolve(None,None),top);
        book.record(top,true);let lower=book.resolve(None,None);assert_eq!(lower.step,Some(1));assert!(!lower.early);
        let restarted=AnswerModes::new(&root.0);assert_eq!(restarted.resolve(None,None),lower);
        let manual=book.resolve(Some("0"),None);assert_eq!(manual.step,None);assert!(!manual.hold);
        book.record(manual,true);assert_eq!(book.resolve(None,None),lower);
        for _ in 0..8{book.record(lower,false);}assert_eq!(book.resolve(None,None),top);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(root.0.join("answer_mode.json")).unwrap().permissions().mode()&0o777,0o600);
    }
}
