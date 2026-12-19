use n8n_rust_runtime::{llm::*,run::{FlowCallbacks,FlowObserver}};
use serde_json::{Value,json};
use std::sync::Mutex;

#[derive(Default)]
struct Events(Mutex<Vec<String>>);
impl FlowCallbacks for Events{
 fn on_callback(&self,node:&str,item:&Value){
 self.0.lock().unwrap().push(format!("callback:{node}:{}",item["route"].as_str().unwrap()));
 }
}
impl FlowObserver for Events{
 fn on_record(&self,node:&'static str,_:&Value){self.0.lock().unwrap().push(node.into())}
}
struct Survey(bool);
#[async_trait::async_trait]
impl ChatModel for Survey{
 async fn complete(&self,_:&str,_:&[Msg])->Result<String,LlmError>{panic!("unexpected chat")}
 async fn decide(&self,req:&DecisionRequest)->Result<Value,LlmError>{
 assert_eq!(req.model,"synthetic/survey");
 assert_eq!(req.state,json!({"delivered":true}));
 assert_eq!(req.questions["delivery"]["type"],"noul");
 if self.0{Ok(json!({"answers":{"delivery":{"type":"noul","noul":0.875}}}))}
 else{Err(LlmError{kind:ErrorKind::Decode,message:"Rejected survey".into()})}
 }
}

#[tokio::main(flavor="current_thread")]
async fn main(){
 let offline=n8n_rust_runtime::offline::Offline::default();
 let uuid=offline.uuid_source();
 let prompts=generated::prompts::embedded().unwrap();
 let mut env=offline.env(&prompts,&uuid);
 let value=generated::run_json("parcel",generated::input_defaults("parcel").unwrap(),&env).await.unwrap();
 assert_eq!(value["output"],true);
 assert_eq!(value["instruction"],"Check whether the parcel arrived.");
 let contract:n8n_rust_runtime::contract::InputContract=serde_json::from_str(include_str!("contract.json")).unwrap();
 for (item,expected) in [
 (json!({}),false),(json!({"express":true}),true),(json!({"express":null}),false),
 (json!({"express":"true"}),false),(json!({"express":false,"unknown":1}),false),
 (json!({"express":true,"extra":null}),true),(json!({"express":true,"extra":4}),true),
 (json!({"express":true,"extra":"x"}),false)
 ]{
 assert_eq!(contract.validate(&item).is_ok(),expected);
 assert_eq!(generated::validate_inputs("routing",&item).is_ok(),expected);
 }
 for slug in ["parcel-post","3-d","gen"]{
 let defaults=generated::input_defaults(slug).unwrap();
 assert_eq!(defaults["gen"],"a\\b\n\u{000c}\"");
 assert_eq!(generated::run_json(slug,defaults,&env).await.unwrap()["output"],true);
 }
 let events=Events::default();
 env.callbacks=Some(&events);
 env.observer=Some(&events);
 for (flag,branch,route) in [(true,"Air","air"),(false,"Ground","ground")]{
 let input=contract.resolve(&json!({"express":flag})).unwrap();
 let value=generated::run_json("routing",input,&env).await.unwrap();
 assert_eq!(value.to_string(),format!(r#"{{"route-name":"{route}","gen":"scheduled"}}"#));
 let typed:generated::routing::RoutingOutput=serde_json::from_value(value).unwrap();
 assert_eq!(typed.route_name.as_deref(),Some(route));
 assert_eq!(typed.gen_.as_deref(),Some("scheduled"));
 let calls=std::mem::take(&mut *events.0.lock().unwrap());
 assert_eq!(calls,["Inputs","Priority",branch,&format!("callback:Notify:{route}"),"Notify","Dispatch"]);
 }
 env.llm=&Survey(true);
 let input=generated::input_defaults("survey").unwrap();
 let result=generated::run_json("survey",input.clone(),&env).await.unwrap();
 assert_eq!(result["stats"]["average"],0.88);
 env.llm=&Survey(false);
 let failure=generated::run_json("survey",input,&env).await.unwrap_err();
 assert_eq!(failure.node,"Assess");
}
