use std::collections::HashMap;
use pulldown_cmark::{Event,Tag,TagEnd,Parser,Options};
pub fn safe_url(raw:&str)->Option<url::Url>{
    let raw=raw.replace("&amp;","&");let u=url::Url::parse(raw.trim()).ok()?;
    if !matches!(u.scheme(),"http"|"https")||!u.username().is_empty()||u.password().is_some(){return None}u.host_str()?;Some(u)
}
fn escape(s:&str)->String{s.chars().flat_map(|c|if "\\`*_[]<>~".contains(c){vec!['\\',c]}else{vec![c]}).collect()}
fn entities(s:&str)->String{
    let mut out=s.replace("&lt;","<").replace("&gt;",">").replace("&quot;","\"").replace("&#39;","'").replace("&nbsp;"," ").replace("&amp;","&");
    let re=regex::Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").unwrap();out=re.replace_all(&out,|c:&regex::Captures|{let n=if let Some(x)=c[1].strip_prefix('x'){u32::from_str_radix(x,16).ok()}else{c[1].parse().ok()};n.and_then(char::from_u32).map(|c|c.to_string()).unwrap_or_default()}).into_owned();out
}
#[derive(Default)]struct Html {tag:String,attrs:HashMap<String,String>,links:Vec<Option<String>>,lists:Vec<Option<u64>>,skip:Vec<String>,pre:bool,table_cols:usize,table_rows:usize}
impl Html {
    fn tag(&mut self,close:bool,out:&mut String){
        let t=self.tag.as_str();
        if ["script","style","iframe","object","embed","noscript"].contains(&t){if close{if self.skip.last().is_some_and(|x|x==t){self.skip.pop();}}else{self.skip.push(t.into());}return}
        if !self.skip.is_empty(){return}
        match t {
            "p"|"div"|"section"|"article"|"details"=>out.push_str("\n\n"),
            "br"=>out.push_str("  \n"),"hr"=>out.push_str("\n\n---\n\n"),
            "h1"|"h2"|"h3"|"h4"|"h5"|"h6"=>{out.push_str("\n\n");if !close{out.push_str(&"#".repeat(t[1..].parse().unwrap_or(2)));out.push(' ');}},
            "strong"|"b"|"summary"=>out.push_str("**"),"em"|"i"=>out.push('*'),"del"|"s"=>out.push_str("~~"),
            "a"=>if close{if let Some(Some(url))=self.links.pop(){out.push_str("](<");out.push_str(&url);out.push_str(">)");}}else{let link=self.attrs.get("href").and_then(|s|safe_url(s)).map(|u|u.to_string());if link.is_some(){out.push('[');}self.links.push(link);},
            "img" if !close=>{let alt=self.attrs.get("alt").cloned().unwrap_or_else(||crate::locale::tr("Иллюстрация").into());if let Some(url)=self.attrs.get("src").and_then(|s|safe_url(s)){out.push_str(&format!("\n\n![{}](<{}>)\n\n",escape(&entities(&alt)),url));}else{out.push_str(&escape(&entities(&alt)));}},
            "ul"|"ol"=>{out.push('\n');if close{self.lists.pop();}else{self.lists.push((t=="ol").then(||self.attrs.get("start").and_then(|s|s.parse().ok()).unwrap_or(1)));}},
            "li"=>{out.push('\n');if !close{out.push_str(&"  ".repeat(self.lists.len().saturating_sub(1).min(8)));if let Some(Some(n))=self.lists.last_mut(){out.push_str(&format!("{}. ",n));*n+=1;}else{out.push_str("- ");}}},
            "pre"=>{self.pre=!close;out.push_str(if close{"\n```\n\n"}else{"\n\n```\n"});},
            "code" if !self.pre=>out.push('`'),"blockquote"=>out.push_str(if close{"\n\n"}else{"\n\n> "}),
            "table"=>{out.push_str("\n\n");if !close{self.table_rows=0;self.table_cols=0;}},
            "tr"=>if close{if self.table_rows==0{out.push('\n');out.push('|');for _ in 0..self.table_cols{out.push_str(" --- |");}}self.table_rows+=1;}else{out.push_str("\n|");self.table_cols=0;},
            "td"|"th"=>if close{out.push_str(" | ");}else{self.table_cols+=1;},
            _=>{}
        }
    }
    fn fragment(&mut self,mut input:&str,out:&mut String){
        // Tokenize tags separately: an HTML block may contain ordinary
        // Markdown between tags, which an XML document parser would discard.
        while !input.is_empty(){
            let Some(start)=input.find('<')else{if self.skip.is_empty(){out.push_str(&if self.pre{entities(input)}else{input.to_string()});}break};
            if self.skip.is_empty(){out.push_str(&if self.pre{entities(&input[..start])}else{input[..start].to_string()});}
            input=&input[start..];
            if input.starts_with("<!--"){if let Some(end)=input.find("-->"){input=&input[end+3..];continue}else{break}}
            let mut quote=None;let mut end=None;
            for (i,ch) in input.char_indices().skip(1){if ch=='\''||ch=='"'{if quote==Some(ch){quote=None}else if quote.is_none(){quote=Some(ch)}}if ch=='>'&&quote.is_none(){end=Some(i+1);break}}
            let Some(end)=end else{if self.skip.is_empty(){out.push_str(input);}break};
            self.tokens(&input[..end],out);input=&input[end..];
        }
    }
    fn tokens(&mut self,input:&str,out:&mut String){
        if let Some(end)=input.strip_prefix("</"){
            self.tag=end.trim_end_matches('>').trim().split_whitespace().next().unwrap_or("").to_ascii_lowercase();self.tag(true,out);return;
        }
        for token in htmlparser::Tokenizer::from(input){match token{
            Ok(htmlparser::Token::ElementStart{local,..})=>{self.tag=local.as_str().to_ascii_lowercase();self.attrs.clear();},
            Ok(htmlparser::Token::Attribute{local,value,..})=>{if let Some(v)=value{self.attrs.insert(local.as_str().to_ascii_lowercase(),entities(v.as_str()));}},
            Ok(htmlparser::Token::ElementEnd{end,..})=>match end{htmlparser::ElementEnd::Close(_,local)=>{self.tag=local.as_str().to_ascii_lowercase();self.tag(true,out);},_=>self.tag(false,out)},
            Ok(htmlparser::Token::Text{text}) if self.skip.is_empty()=>out.push_str(&if self.pre{entities(text.as_str())}else{text.as_str().to_string()}),
            _=>{}
        }}
    }
}
pub fn normalize(input:&str)->String{
    let input=input.chars().take(350_000).collect::<String>();let mut out=String::new();let mut html=Html::default();let mut last=0;
    for (event,range) in Parser::new_ext(&input,Options::ENABLE_TABLES|Options::ENABLE_STRIKETHROUGH).into_offset_iter(){if matches!(event,Event::Html(_)|Event::InlineHtml(_)){if last<=range.start{out.push_str(&input[last..range.start]);html.fragment(&input[range.clone()],&mut out);last=range.end;}}}
    out.push_str(&input[last..]);out
}
#[derive(Debug,Clone,Default)]pub struct Block{pub kind:i32,pub level:i32,pub prefix:String,pub markdown:String,pub plain:String,pub url:String,pub alt:String}
fn flush(current:&mut Block,blocks:&mut Vec<Block>){if !current.plain.trim().is_empty(){let mut b=std::mem::take(current);if b.kind==1{b.markdown=format!("**{}**",b.markdown);}blocks.push(b);}else{*current=Block::default();}}
pub fn parse(raw:&str)->Vec<Block>{
    let source=normalize(raw);let mut blocks=vec![];let mut current=Block::default();let mut lists:Vec<Option<u64>>=vec![];let mut links=vec![];let mut image:Option<Block>=None;let mut quote=0;let mut table=false;let mut rows:Vec<Vec<String>>=vec![];let mut row=vec![];let mut cell=String::new();
    for event in Parser::new_ext(&source,Options::ENABLE_TABLES|Options::ENABLE_STRIKETHROUGH|Options::ENABLE_TASKLISTS){
        if blocks.len()>=1200{break}
        match event {
            Event::Start(Tag::Table(_))=>{flush(&mut current,&mut blocks);table=true;rows.clear();},
            Event::Start(Tag::TableHead|Tag::TableRow)=>row.clear(),
            Event::Start(Tag::TableCell)=>cell.clear(),Event::End(TagEnd::TableCell)=>row.push(cell.trim().to_string()),
            Event::End(TagEnd::TableHead|TagEnd::TableRow)=>rows.push(std::mem::take(&mut row)),
            Event::End(TagEnd::Table)=>{table=false;let cols=rows.iter().map(Vec::len).max().unwrap_or(0).min(16);let widths=(0..cols).map(|i|rows.iter().map(|r|r.get(i).map(|x|x.chars().count()).unwrap_or(0)).max().unwrap_or(0).min(48)).collect::<Vec<_>>();let plain=rows.iter().map(|r|(0..cols).map(|i|{let text=r.get(i).cloned().unwrap_or_default();format!("{}{}",text," ".repeat(widths[i].saturating_sub(text.chars().count())))}).collect::<Vec<_>>().join("  │  ")).collect::<Vec<_>>().join("\n");blocks.push(Block{kind:4,plain,..Default::default()});},
            Event::Text(t)|Event::Code(t) if table=>{cell.push_str(&t);},
            Event::Start(Tag::Paragraph)=>{if !current.plain.is_empty(){flush(&mut current,&mut blocks);}current.kind=if quote>0{5}else{0};current.level=lists.len().saturating_sub(1).min(8) as i32;},
            Event::Start(Tag::Heading{level,..})=>{flush(&mut current,&mut blocks);current.kind=1;current.level=level as i32;},
            Event::Start(Tag::CodeBlock(_))=>{flush(&mut current,&mut blocks);current.kind=2;},
            Event::End(TagEnd::Paragraph|TagEnd::Heading(_)|TagEnd::CodeBlock)=>flush(&mut current,&mut blocks),
            Event::Start(Tag::List(start))=>{flush(&mut current,&mut blocks);lists.push(start);},
            Event::End(TagEnd::List(_))=>{flush(&mut current,&mut blocks);lists.pop();},
            Event::Start(Tag::Item)=>{flush(&mut current,&mut blocks);current.level=lists.len().saturating_sub(1).min(8) as i32;current.prefix=if let Some(Some(n))=lists.last_mut(){let p=format!("{n}.");*n+=1;p}else{"•".into()};},
            Event::End(TagEnd::Item)=>flush(&mut current,&mut blocks),
            Event::Start(Tag::BlockQuote(_))=>{quote+=1;current.kind=5;},Event::End(TagEnd::BlockQuote(_))=>{flush(&mut current,&mut blocks);quote-=1;},
            Event::Start(Tag::Image{dest_url,..})=>{flush(&mut current,&mut blocks);image=Some(Block{kind:3,url:safe_url(&dest_url).map(|u|u.to_string()).unwrap_or_default(),..Default::default()});},
            Event::End(TagEnd::Image)=>{if let Some(mut b)=image.take(){if b.alt.is_empty(){b.alt=crate::locale::tr("Иллюстрация").into();}blocks.push(b);}},
            Event::Text(text)=>{if let Some(b)=image.as_mut(){b.alt.push_str(&text);}else{current.plain.push_str(&text);current.markdown.push_str(&if current.kind==2{text.to_string()}else{escape(&text)});}},
            Event::Code(text)=>{current.plain.push_str(&text);current.markdown.push_str(&format!("`{}`",text.replace('`',"'")));},
            Event::Start(Tag::Strong)=>current.markdown.push_str("**"),Event::End(TagEnd::Strong)=>current.markdown.push_str("**"),
            Event::Start(Tag::Emphasis)=>current.markdown.push('*'),Event::End(TagEnd::Emphasis)=>current.markdown.push('*'),
            Event::Start(Tag::Strikethrough)=>current.markdown.push_str("~~"),Event::End(TagEnd::Strikethrough)=>current.markdown.push_str("~~"),
            Event::Start(Tag::Link{dest_url,..})=>{let url=safe_url(&dest_url).map(|u|u.to_string());if url.is_some(){current.markdown.push('[');}links.push(url);},
            Event::End(TagEnd::Link)=>{if let Some(Some(u))=links.pop(){current.markdown.push_str(&format!("](<{u}>)"));}},
            Event::SoftBreak=>{current.plain.push(' ');current.markdown.push(' ');},Event::HardBreak=>{current.plain.push('\n');current.markdown.push_str("  \n");},
            Event::TaskListMarker(done)=>current.prefix=if done{"☑"}else{"☐"}.into(),
            Event::Rule=>{flush(&mut current,&mut blocks);blocks.push(Block{kind:6,..Default::default()});},
            _=>{}
        }
    }
    flush(&mut current,&mut blocks);if blocks.is_empty(){blocks.push(Block{plain:crate::locale::tr("Автор пока не добавил описание.").into(),markdown:crate::locale::tr("Автор пока не добавил описание.").into(),..Default::default()});}blocks
}
