mod device;

use crate::{
    agent::{self, Notice, Notify, Prompt},
    config::{Config, Credentials, Wire},
    control, media,
    metrics::{Meter, Usage},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use device::{Mic, Playback, Utterance};
use futures_util::{SinkExt, StreamExt, stream::FuturesUnordered};
use serde_json::{Value as V, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tny_kernel::journal::Media;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
    },
};

pub enum Event {
    Ready,
    Heard(String),
    Said(String),
    Ask {
        question: String,
        audio: Option<Media>,
        answer: oneshot::Sender<String>,
    },
    Stats(Usage),
    Closed(Result<()>),
}

type Socket = WebSocketStream<reqwest::Upgraded>;
type Deliver = Arc<dyn Fn(Event) + Send + Sync>;

fn settings(cfg: &Config) -> V {
    let mut fields = json!({"question":{"type":"string","description":"A complete request with context, in the user's language."}});
    if cfg.model.contains("astra") && cfg.wire == Wire::Responses {
        fields["include_audio"] = json!({"type":"boolean","description":"Pass the last utterance to Astra if the user asked about sound, music or tone."});
    }
    let format = json!({"type":"audio/pcm","rate":device::RATE});
    json!({"type":"session.update","session":{
        "type":"realtime","model":cfg.voice_model,"output_modalities":["audio"],
        "instructions":"You are Tiny's conversational voice. Speak briefly. For work, questions about files, coding, or attachments, send a self-contained request to ask_agent. The same agent owns the terminal and conversation. Report results honestly. Do not claim an action before receiving its result.",
        "audio":{"input":{"format":format,"noise_reduction":{"type":"near_field"},"transcription":{"model":"gpt-4o-mini-transcribe"},
            "turn_detection":{"type":"server_vad","interrupt_response":true,"create_response":true,"silence_duration_ms":480}},
            "output":{"format":format,"voice":"marin"}},
        "tools":[{"type":"function","name":"ask_agent","description":"Ask the active agent to do work or inspect attached media.",
            "parameters":{"type":"object","properties":fields,"required":["question"],"additionalProperties":false}}]
    }})
}

async fn connect(cfg: &Config) -> Result<Socket> {
    let Credentials::Key(key) = cfg.credentials()? else {
        bail!("realtime voice needs an OpenAI API key")
    };
    ensure!(!key.is_empty(), "realtime voice needs an API key");
    ensure!(
        cfg.provider == "openai" || cfg.provider == "local",
        "select an OpenAI Realtime endpoint for voice"
    );
    let nonce = generate_key();
    let response = cfg
        .http
        .client()?
        .get(format!("{}/realtime", cfg.base))
        .query(&[("model", &cfg.voice_model)])
        .version(reqwest::Version::HTTP_11)
        .bearer_auth(key)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &nonce)
        .send()
        .await?;
    ensure!(
        response.status() == 101,
        "realtime handshake returned HTTP {}",
        response.status().as_u16()
    );
    ensure!(
        response
            .headers()
            .get("sec-websocket-accept")
            .and_then(|s| s.to_str().ok())
            == Some(derive_accept_key(nonce.as_bytes()).as_str()),
        "invalid WebSocket handshake"
    );
    Ok(WebSocketStream::from_raw_socket(response.upgrade().await?, Role::Client, None).await)
}

async fn send(ws: &mut Socket, event: V) -> Result<()> {
    ws.send(Message::Text(event.to_string().into())).await?;
    Ok(())
}

async fn delegate(id: String, rx: oneshot::Receiver<String>) -> V {
    let result = rx
        .await
        .unwrap_or_else(|_| "The agent was interrupted".into());
    let end = result.floor_char_boundary(24000);
    json!({"type":"conversation.item.create","item":{"type":"function_call_output","call_id":id,"output":&result[..end]}})
}

fn text(v: &V, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

async fn session(cfg: Config, pcm: bool, notify: Deliver) -> Result<()> {
    let mut socket = tokio::time::timeout(Duration::from_secs(25), connect(&cfg)).await??;
    send(&mut socket, settings(&cfg)).await?;
    let mut input = None::<Mic>;
    let mut playback = None::<Playback>;
    let mut utterance = Utterance::default();
    let mut tasks = FuturesUnordered::new();
    let mut issued = std::collections::HashSet::new();
    let mut responding = false;
    let mut discarded = None::<String>;
    let mut waiting = false;
    let mut deadline = Some(tokio::time::Instant::now() + Duration::from_secs(20));
    let mut eof = false;
    let mut bytes = 0;
    let mut sample = None;
    let mut active = None::<(Meter, Instant)>;
    let mut next_frame = tokio::time::Instant::now();

    loop {
        tokio::select! {
            _=async{if let Some(d)=deadline{tokio::time::sleep_until(d).await}},if deadline.is_some()=>bail!("realtime response timed out"),
            buffer=async {
                if pcm {tokio::time::sleep_until(next_frame).await;}
                input.as_mut().unwrap().frame().await
            },if input.is_some() && !eof=>{
                match buffer?{
                    Some(mut data)=>{
                        if let Some(b)=sample.take(){data.insert(0,b);}
                        if data.len()%2==1{sample=data.pop();}
                        if data.is_empty(){continue;}
                        bytes+=data.len();
                        next_frame=tokio::time::Instant::now()+Duration::from_secs_f64(data.len() as f64/48000.);
                        utterance.append(&data);
                        send(&mut socket,json!({"type":"input_audio_buffer.append","audio":B64.encode(data)})).await?;
                    }
                    None=>{
                        ensure!(pcm,"microphone stopped · check the default recording device");
                        ensure!(sample.is_none(),"truncated PCM sample");
                        eof=true;
                        deadline=Some(tokio::time::Instant::now()+Duration::from_secs(90));
                        if !responding && tasks.is_empty(){
                            if bytes<4800 {break;}
                            // EOF can commit the last utterance before server VAD fires.
                            utterance.stop(u64::MAX);
                            send(&mut socket,json!({"type":"input_audio_buffer.commit"})).await?;
                            send(&mut socket,json!({"type":"response.create"})).await?;
                            responding=true;
                        }
                    }
                }
            }
            result=async {playback.as_mut().unwrap().stopped().await},if playback.is_some()=>{
                result?;
                bail!("audio playback stopped unexpectedly");
            }
            Some(message)=tasks.next(),if !tasks.is_empty()=>{
                send(&mut socket,message).await?;
                waiting=true;
            }
            packet=socket.next()=>{
                let Some(message)=packet else{break;};
                let s=match message?{
                    Message::Text(s)=>s,Message::Close(_)=>break,
                    Message::Ping(_)=>{socket.flush().await?;continue;}
                    _=>continue
                };
                let event:V=serde_json::from_str(&s)?;
                match event["type"].as_str().unwrap_or("") {
                    "error"=>{
                        let code=text(&event["error"],"code");
                        let param=text(&event["error"],"param");
                        if code=="input_audio_buffer_commit_empty" && eof{continue;}
                        bail!("realtime error {code} {param}");
                    }
                    "session.updated" if input.is_none()=>{
                        input=Some(Mic::start(pcm).await?);deadline=None;
                        notify(Event::Ready);
                    }
                    "input_audio_buffer.speech_started"=>{
                        utterance.start(event["audio_start_ms"].as_u64().unwrap_or(0));
                        if let Some(player)=playback.take(){
                            if let Some(ms)=player.unplayed(){
                                send(&mut socket,json!({"type":"conversation.item.truncate","item_id":player.item,"content_index":player.content,"audio_end_ms":ms})).await?;
                            }
                            discarded=Some(player.item.clone());
                        }
                    }
                    "input_audio_buffer.speech_stopped"=>{
                        utterance.stop(event["audio_end_ms"].as_u64().unwrap_or(u64::MAX));
                        bytes=0;
                        responding=true;
                    }
                    "conversation.item.input_audio_transcription.completed"=>notify(Event::Heard(text(&event,"transcript"))),
                    "response.created"=>{responding=true;active=Some((Meter::new(),Instant::now()));}
                    "response.output_audio.delta"=>{
                        let id=text(&event,"item_id");
                        if discarded.as_ref()==Some(&id){continue;}
                        if let Some((m,_))=&mut active{m.first();}
                        if playback.as_ref().is_none_or(|p|p.item!=id){
                            playback=Some(Playback::start(id,event["content_index"].as_u64().unwrap_or(0),pcm)?);
                        }
                        playback.as_mut().unwrap().append(B64.decode(text(&event,"delta"))?)?;
                    }
                    "response.output_audio_transcript.done"=>notify(Event::Said(text(&event,"transcript"))),
                    "response.done"=>{
                        responding=false;
                        let response=&event["response"];
                        ensure!(response["status"]!="failed","realtime model failed");
                        if let Some((mut m,start))=active.take(){
                            let mut usage=response["usage"].clone();
                            if let Some(c)=usage["input_token_details"]["cached_tokens"].as_u64(){usage["input_tokens_details"]=json!({"cached_tokens":c});}
                            m.request(Wire::Responses,start.elapsed(),&usage);
                            notify(Event::Stats(m.finish()));
                        }
                        if response["status"]=="completed"{
                            for call in response["output"].as_array().into_iter().flatten().filter(|c|c["type"]=="function_call"){
                                let id=text(call,"call_id");
                                ensure!(call["name"]=="ask_agent" && !id.is_empty(),"unexpected realtime tool");
                                if !issued.insert(id.clone()){continue;}
                                let args:V=serde_json::from_str(&text(call,"arguments"))?;
                                let question=text(&args,"question");
                                ensure!(!question.is_empty(),"voice handoff missing question");
                                let audio=if args["include_audio"]==true && cfg.model.contains("astra") && cfg.wire==Wire::Responses && !utterance.last.is_empty(){
                                    Some(Media{name:"utterance.pcm".into(),mime:"audio/pcm".into(),data:B64.encode(&utterance.last)})
                                }else{None};
                                let (answer,rx)=oneshot::channel();
                                notify(Event::Ask{question,audio,answer});
                                tasks.push(delegate(id,rx));
                            }
                        }
                        if eof && tasks.is_empty() && !waiting {break;}
                    }
                    _=>{}
                }
            }
        }
        if waiting && !responding && tasks.is_empty() {
            send(&mut socket, json!({"type":"response.create"})).await?;
            responding = true;
            waiting = false;
        }
    }
    ensure!(input.is_some(), "voice session closed during setup");
    drop(input);
    if let Some(player) = playback {
        player.drain().await?;
    }
    let _ = socket.close(None).await;
    Ok(())
}

pub fn start(
    cfg: Config,
    pcm: bool,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> oneshot::Sender<()> {
    let notify: Deliver = Arc::new(emit);
    let (stop, rx) = oneshot::channel();
    tokio::spawn(async move {
        let result = tokio::select! {_=rx=>Ok(()),result=session(cfg,pcm,notify.clone())=>result};
        notify(Event::Closed(result));
    });
    stop
}
pub async fn cli(cfg: Config, args: &crate::config::Args) -> Result<()> {
    let mut session = control::open(&cfg, args.resume.as_deref())?;
    if let Some(path) = &args.harness {
        session.install(&std::fs::read_to_string(path)?)?;
    }
    let mut media = args
        .attach
        .iter()
        .map(|p| media::read(p))
        .collect::<Result<Vec<_>>>()?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = start(cfg.clone(), args.pcm, move |e| {
        let _ = tx.send(e);
    });
    let notify: Notify = Arc::new(|event| match event {
        Notice::Stats(u) => eprintln!(" agent · {}", u.line()),
        Notice::Running(s) => eprintln!(" $ {}", tny_ui::single(&s)),
        Notice::Confirm(_, tx) => {
            let _ = tx.send(false);
        }
        Notice::Info(s) => eprintln!(" {}", tny_ui::clean(&s)),
        _ => {}
    });
    loop {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>{let _=stop.send(());break;}
            event=rx.recv()=>match event.context("voice task stopped")?{
                Event::Ready=>eprintln!(" ◉ listening · {} · ctrl-c stop",tny_ui::single(&cfg.voice_model)),
                Event::Heard(text)=>eprintln!(" > {}",tny_ui::clean(&text)),
                Event::Said(text)=>eprintln!(" ‹ {}",tny_ui::clean(&text)),
                Event::Ask{question,audio,answer}=>{
                    let mut files=std::mem::take(&mut media);
                    files.extend(audio);
                    let result=agent::turn(&cfg,&mut session,Prompt::new(&cfg,question,files),&agent::Inputs::default(),&notify,async{let _=tokio::signal::ctrl_c().await;}).await;
                    let _=answer.send(result.error.unwrap_or(result.output));
                }
                Event::Stats(u)=>eprintln!(" voice · {}",u.line()),
                Event::Closed(result)=>return result,
            }
        }
    }
    Ok(())
}
