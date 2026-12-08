#[path="../src/bin/win/diagnostics.rs"] mod diagnostics;
#[path="../src/bin/win/clock.rs"] mod clock;

#[path="../src/bin/win/trial.rs"] mod trial;

// export() reports a busy writer as a retryable error by design (see
// diagnostics.rs); tests must retry it instead of unwrapping. Bounded: 100
// attempts x 10 ms. Terminal errors ("Writer closed") still fail at once.
fn export_retry(log:&diagnostics::Log)->std::path::PathBuf{for _ in 0..100{match log.export(){Ok(p)=>return p,Err(e) if e.to_string().contains("retry")=>std::thread::sleep(std::time::Duration::from_millis(10)),Err(e)=>panic!("export failed: {e}"),}}panic!("export stayed busy after 100 retries")}

#[test]fn sustained_numeric_logging_remains_bounded_without_failing_audio_contract(){use diagnostics::{Log,Event};let root=std::env::temp_dir().join(format!("clear-mic-long-log-{}",std::process::id()));std::fs::create_dir_all(&root).unwrap();{let log=Log::new(root.clone()).unwrap();for _ in 0..100_000{log.event(Event::Processed);log.event(Event::ClockCorrection(0));log.event(Event::RenderQueue{queued:13_440,packets:14_400_000});}std::thread::sleep(std::time::Duration::from_millis(250));let(_dropped,failed)=log.counts();assert_eq!(failed,0,"Bounded burst must not claim disk failure");}for p in std::fs::read_dir(&root).unwrap(){let p=p.unwrap();assert!(p.metadata().unwrap().len()<=262144,"Original log exceeded fixed cap");}std::fs::remove_dir_all(root).unwrap();}
#[test]fn long_log_keeps_new_tail_after_many_flushes(){use diagnostics::{Log,Event};let root=std::env::temp_dir().join(format!("clear-mic-long-tail-{}",std::process::id()));std::fs::create_dir_all(&root).unwrap();{let log=Log::new(root.clone()).unwrap();for _ in 0..100{for _ in 0..1000{log.event(Event::RenderQueue{queued:13440,packets:14_400_000});}std::thread::sleep(std::time::Duration::from_millis(10));let p=export_retry(&log);assert!(std::fs::metadata(p).unwrap().len()<=1_048_576);}std::thread::sleep(std::time::Duration::from_millis(20));log.event(Event::WindowsError(424242));let p=export_retry(&log);let text=std::fs::read_to_string(p).unwrap();println!("Long-log tail bytes={} sentinel={}",text.len(),text.contains("18 424242"));assert!(text.contains("18 424242"),"Latest bounded tail lost after long run");assert_eq!(log.counts().1,0);}std::fs::remove_dir_all(root).unwrap();}
