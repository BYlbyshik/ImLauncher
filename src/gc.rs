//! HotSpot GC configuration shared by launcher defaults and build overrides.
use crate::core::models::LaunchSettings;
fn collector_arg(value:&str)->Option<&'static str>{match value{"g1"=>Some("UseG1GC"),"zgc"=>Some("UseZGC"),"shenandoah"=>Some("UseShenandoahGC"),"parallel"=>Some("UseParallelGC"),"serial"=>Some("UseSerialGC"),"cms"=>Some("UseConcMarkSweepGC"),_=>None}}
pub fn selector(arg:&str)->Option<&'static str>{["g1","zgc","shenandoah","parallel","serial","cms"].into_iter().find(|c|Some(arg.strip_prefix("-XX:+").unwrap_or(""))==collector_arg(c))}
pub fn custom_args(text:&str)->Result<Vec<String>,String>{
    let args=crate::performance::parse_jvm_args(text)?;
    if args.iter().any(|a|!a.starts_with("-XX:")&&!a.starts_with("-Xlog:")&&a!="-verbose:gc"){return Err(crate::locale::tr("Здесь допустимы параметры GC: -XX:…, -Xlog:gc… или -verbose:gc. Память и остальные параметры задаются отдельно.").into())}
    if args.iter().filter(|a|selector(a).is_some()).count()>1{return Err(crate::locale::tr("В строке GC выбери только один сборщик мусора.").into())}Ok(args)
}
pub fn validate(s:&LaunchSettings)->Result<(),String>{
    let g=&s.garbage_collector;
    if g.collector!="auto"&&collector_arg(&g.collector).is_none(){return Err(crate::locale::tr("Неизвестный сборщик мусора").into())}
    if g.pause_ms>2000||g.parallel_threads>256||g.concurrent_threads>256{return Err(crate::locale::tr("Пауза GC: 0–2000 мс, число потоков: 0–256. Ноль означает автоматический выбор.").into())}
    if g.custom_enabled{custom_args(&g.custom_args)?;}Ok(())
}
pub fn plan(s:&LaunchSettings,major:u32)->Result<Vec<String>,String>{
    validate(s)?;let g=&s.garbage_collector;
    let custom=if g.custom_enabled{custom_args(&g.custom_args)?}else{vec![]};
    let advanced=if s.advanced{crate::performance::parse_jvm_args(&s.extra_jvm_args)?}else{vec![]};
    let manual=custom.iter().chain(advanced.iter()).filter_map(|a|selector(a)).last();
    let mut choice=g.collector.as_str();if choice=="auto"{choice=match s.gc_preset.as_str(){"smooth"=>"g1","memory"=>"serial",_=>"auto"};}
    if let Some(value)=manual{choice=value;}
    match choice {
        "cms" if !(8..=13).contains(&major)=>return Err(crate::locale::formatted("CMS недоступен в Java {major}. Для этой Java выбери G1, ZGC или Авто.", &[], &[("major", format!("{}", major))])),
        "zgc"|"shenandoah" if major<17=>return Err(crate::locale::formatted("Для {choice} в ImLauncher нужна Java 17 или новее. Сейчас выбрана Java {major}.", &[], &[("choice", format!("{}", choice)), ("major", format!("{}", major))])),
        _=>{}
    }
    let mut args=vec![];
    if let Some(flag)=collector_arg(choice){args.push(format!("-XX:+{flag}"));}
    let tuning=manual.is_none();
    if tuning {
        let pause=if g.pause_ms==0&&s.gc_preset=="smooth"&&choice=="g1"{80}else{g.pause_ms};
        if pause>0 {if !matches!(choice,"auto"|"g1"|"parallel"){return Err(crate::locale::tr("Целевая пауза применяется к G1 и Parallel. Для этого сборщика оставь 0 или используй свои параметры.").into())}args.push(format!("-XX:MaxGCPauseMillis={pause}"));}
        if g.parallel_threads>0{if choice=="serial"{return Err(crate::locale::tr("Serial GC использует один поток. Оставь число потоков 0.").into())}args.push(format!("-XX:ParallelGCThreads={}",g.parallel_threads));}
        if g.concurrent_threads>0{if matches!(choice,"serial"|"parallel"){return Err(crate::locale::tr("У выбранного сборщика нет конкурентных потоков. Оставь 0.").into())}args.push(format!("-XX:ConcGCThreads={}",g.concurrent_threads));}
        if g.string_deduplication {if choice!="g1"{return Err(crate::locale::tr("Для устранения одинаковых строк выбери G1.").into())}args.push("-XX:+UseStringDeduplication".into());}
    }
    if choice=="zgc"&&g.generational&&(21..=22).contains(&major){args.push("-XX:+ZGenerational".into());}
    if g.pre_touch{args.push("-XX:+AlwaysPreTouch".into());}
    if g.disable_explicit_gc{args.push("-XX:+DisableExplicitGC".into());}
    for arg in custom {merge(&mut args,arg);}
    // A manually selected collector in the general JVM field also belongs to
    // the preflight, but other JVM/agent arguments are never executed here.
    for arg in advanced.into_iter().filter(|a|selector(a).is_some()){merge(&mut args,arg);}
    Ok(args)
}
pub fn key(arg:&str)->Option<&str>{arg.strip_prefix("-XX:").map(|s|s.trim_start_matches(['+','-']).split('=').next().unwrap_or(s))}
pub fn merge(args:&mut Vec<String>,arg:String){if selector(&arg).is_some(){args.retain(|a|selector(a).is_none());}if let Some(k)=key(&arg){args.retain(|a|key(a)!=Some(k));}args.push(arg);}
pub fn apply(args:&mut Vec<String>,s:&LaunchSettings,major:u32)->Result<(),String>{
    let plan=plan(s,major)?;
    // Mojang/loader profiles may contain a complete G1 preset. Clear it when
    // choosing a collector; leaving it behind can break Serial/CMS/ZGC.
    if plan.iter().any(|a|selector(a).is_some()) {
        args.retain(|a| !selector(a).is_some()&&!key(a).is_some_and(|k|k.starts_with("G1")||k.starts_with("CMS")||["MaxGCPauseMillis","ParallelGCThreads","ConcGCThreads","UseStringDeduplication","ZGenerational"].contains(&k)));
    }
    for arg in plan{merge(args,arg);}Ok(())
}
pub fn preflight(java:&std::path::Path,s:&LaunchSettings,major:u32)->Result<(),String>{
    let plan=plan(s,major)?;if plan.is_empty(){return Ok(())}
    let console=crate::runtime::java::console_java_path(java);
    let mut cmd=std::process::Command::new(console);
    cmd.args(plan.iter().filter(|a|!a.starts_with("-Xlog:")&&a.as_str()!="-verbose:gc"&&!key(a).is_some_and(|k|k=="OnError"||k=="OnOutOfMemoryError")));
    cmd.args(["-XX:-AlwaysPreTouch","-XX:-UseLargePages","-Xms16M"]);cmd.arg(format!("-Xmx{}M",s.max_memory_mb.max(1024)));cmd.arg("-version");
    cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]{use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
    let mut child=cmd.spawn().map_err(|e|crate::locale::formatted("Не удалось проверить GC: {e}", &[], &[("e", format!("{}", e))]))?;
    let stderr=child.stderr.take();
    let reader=std::thread::spawn(move||{use std::io::Read;let mut out=String::new();if let Some(r)=stderr{let _=r.take(96*1024).read_to_string(&mut out);}out});
    let start=std::time::Instant::now();
    loop{match child.try_wait(){
        Ok(Some(status))=>{let details=reader.join().unwrap_or_default();return if status.success(){Ok(())}else{Err(crate::locale::formatted("Выбранная Java {major} не принимает параметры сборщика мусора. Измени GC или его параметры в настройках игры.\n{}", &[format!("{}", details.chars().take(2400).collect::<String>())], &[("major", format!("{}", major))]))}},
        Ok(None) if start.elapsed()<std::time::Duration::from_secs(8)=>std::thread::sleep(std::time::Duration::from_millis(25)),
        _=>{let _=child.kill();let _=child.wait();let _=reader.join();return Err(crate::locale::tr("Проверка GC не завершилась за 8 секунд. Проверь выбранную Java.").into());}
    }}
}

pub fn probe(output:&std::path::Path)->Result<(),Box<dyn std::error::Error>>{
    std::fs::create_dir_all(output)?;let root=std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(||"C:\\Program Files".into()));let mut runtimes=std::collections::BTreeMap::new();
    for folder in [root.join("Java"),root.join("Eclipse Adoptium")] {
        if let Ok(entries)=std::fs::read_dir(folder){for entry in entries.flatten(){let java=entry.path().join("bin/java.exe");if java.is_file(){if let Some(major)=crate::runtime::java::java_major(&java){runtimes.entry(major).or_insert(java);}}}}
    }
    let mut cases=vec![];
    for (major,java) in runtimes {
        for collector in ["g1","zgc","shenandoah","parallel","serial","cms"] {
            let mut s=LaunchSettings::default();s.max_memory_mb=1024;s.garbage_collector.collector=collector.into();
            let result=match plan(&s,major){Err(e)=>("blocked_by_version",Some(e)),Ok(_)=>match preflight(&java,&s,major){Ok(())=>("accepted",None),Err(e)=>("rejected_by_java",Some(e))}};
            cases.push(serde_json::json!({"java":java,"major":major,"collector":collector,"status":result.0,"detail":result.1}));
        }
        if major==21 {
            let mut s=LaunchSettings::default();s.max_memory_mb=1024;s.garbage_collector.collector="g1".into();s.garbage_collector.pause_ms=120;s.garbage_collector.parallel_threads=2;s.garbage_collector.string_deduplication=true;
            cases.push(serde_json::json!({"major":major,"case":"custom_g1","accepted":preflight(&java,&s,major).is_ok()}));
            s.garbage_collector.custom_enabled=true;s.garbage_collector.custom_args="-XX:ImLauncherInvalidFlag=1".into();
            cases.push(serde_json::json!({"major":major,"case":"invalid_gc_option","rejected":preflight(&java,&s,major).is_err()}));
        }
    }
    std::fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"game_started":false,"cases":cases}))?)?;Ok(())
}
