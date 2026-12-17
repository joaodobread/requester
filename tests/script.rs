//! Scripts de verdade, com rede local quando preciso.

use requester::engine::Engine;
use requester::model::*;
use requester::script::*;
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn server() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(80))).unwrap();
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                all.extend(&buf[..n]);
            }
            let text = serde_json::json!({"got": String::from_utf8_lossy(&all), "token": "t-9"}).to_string();
            let _ = write!(s, "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        }
    });
    port
}

fn workspace() -> (Workspace, Request) {
    let r = Request {
        name: "R".into(),
        method: "POST".into(),
        url: "{{base}}/u/:id?a=1".into(),
        path_params: vec![KeyValue::new("id", "7")],
        headers: vec![KeyValue::new("X-A", "1")],
        body: Body { mode: BodyMode::Json, text: "{\"n\": {{n}}}".into(), ..Default::default() },
        ..Default::default()
    };
    let inner = Folder {
        name: "Inner".into(),
        variables: vec![KeyValue::new("shared", "inner")],
        items: vec![Node::Request(Box::new(r.clone()))],
        ..Default::default()
    };
    let root = Folder {
        name: "Root".into(),
        variables: vec![KeyValue::new("shared", "root"), KeyValue::new("only", "root")],
        items: vec![Node::Folder(inner)],
        ..Default::default()
    };
    let env = Environment { name: "Dev".into(), variables: vec![KeyValue::new("base", "http://h")], ..Default::default() };
    let ws = Workspace {
        items: vec![Node::Folder(root)],
        globals: vec![KeyValue::new("g", "1")],
        active_env: Some(env.id),
        environments: vec![env],
        ..Default::default()
    };
    (ws, r)
}

fn finish(job: &ScriptJob) -> Outcome {
    let start = Instant::now();
    loop {
        if let Some(o) = job.poll() {
            return o;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "o script travou");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn input(ws: &Workspace, r: &Request, session: &Session, phase: Phase, code: &[&str]) -> Input {
    let sources = code.iter().map(|c| Source { origin: "S".into(), code: (*c).into() }).collect();
    let mut input = Input::new(ws, session, r, phase, sources);
    if phase == Phase::Post {
        input.response = Some(ResponseData {
            code: 200,
            status: "OK".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: "{\"token\":\"abc\",\"items\":[1,2,3],\"user\":{\"name\":\"Zé\",\"tags\":[\"x\"]},\"nil\":null}".into(),
            elapsed: Duration::from_millis(123),
        });
    }
    input
}

fn run(phase: Phase, code: &str) -> Outcome {
    let (ws, r) = workspace();
    let mut engine = Engine::new().unwrap();
    let job = ScriptJob::start(
        input(&ws, &r, &Session::new(&ws, r.id), phase, &[code]),
        engine.fetcher(&ws.settings),
        Arc::new(|| {}),
    );
    finish(&job)
}

fn logs(o: &Outcome) -> Vec<&str> {
    o.logs.iter().map(|l| l.text.as_str()).collect()
}

#[test]
fn variables_are_saved_in_the_right_place() {
    let (mut ws, r) = workspace();
    let mut session = Session::new(&ws, r.id);
    let mut engine = Engine::new().unwrap();
    let code = "
        pm.environment.set('token', 123);
        pm.environment.set('obj', {a: 1});
        pm.globals.unset('g');
        pm.collectionVariables.set('only', 'changed');
        pm.variables.set('n', 5);
        console.log(pm.variables.get('shared'), pm.variables.get('token') === 123, pm.environment.name, pm.variables.has('zz'));
        console.log(pm.variables.replaceIn('{{base}}/{{n}}/{{$randomInt(3, 3)}}/{{nope}}'));
        pm.request.headers.upsert({key: 'x-a', value: '2'});
        pm.request.url.query.add({key: 'q', value: 'a&b'});
        pm.request.body.raw = JSON.stringify({sum: 1});";
    let job = ScriptJob::start(input(&ws, &r, &session, Phase::Pre, &[code, "console.log(pm.variables.get('n') + 1)"]), engine.fetcher(&ws.settings), Arc::new(|| {}));
    let mut o = finish(&job);
    assert_eq!(o.error, None);
    assert_eq!(logs(&o), ["inner true Dev false", "http://h/5/3/{{nope}}", "6"]);
    assert!(session.apply(&mut ws, &mut o));
    let env = ws.active_environment().unwrap();
    assert_eq!(env.variables[1..], [KeyValue::new("token", "123"), KeyValue::new("obj", "{\"a\":1}")]);
    assert!(ws.globals.is_empty());
    let Node::Folder(root) = &ws.items[0] else { panic!() };
    assert_eq!(root.variables, [KeyValue::new("shared", "root"), KeyValue::new("only", "changed")]);
    assert_eq!(session.scope(&ws, r.id).get("n").unwrap().0, "5");

    let changed = o.request.unwrap();
    assert_eq!(changed.url, "{{base}}/u/:id?a=1&q=a%26b");
    assert_eq!((changed.headers.len(), changed.headers[0].value.as_str()), (1, "2"));
    assert_eq!((changed.body.mode, changed.body.text.as_str()), (BodyMode::Json, "{\"sum\":1}"));
    assert_eq!(changed.path_params, r.path_params);

    // As variáveis locais chegam ao script de depois com o tipo original.
    let job = ScriptJob::start(input(&ws, &r, &session, Phase::Post, &["console.log(pm.variables.get('n') === 5)"]), engine.fetcher(&ws.settings), Arc::new(|| {}));
    assert_eq!(logs(&finish(&job)), ["true"]);
}

#[test]
fn without_environment_values_last_for_the_request() {
    let (mut ws, r) = workspace();
    ws.active_env = None;
    let mut session = Session::new(&ws, r.id);
    let mut engine = Engine::new().unwrap();
    let job = ScriptJob::start(input(&ws, &r, &session, Phase::Pre, &["pm.environment.set('base', 'http://x')"]), engine.fetcher(&ws.settings), Arc::new(|| {}));
    let mut o = finish(&job);
    assert!(!session.apply(&mut ws, &mut o));
    assert_eq!((o.logs.len(), o.logs[0].level), (1, Level::Warn));
    assert_eq!(session.scope(&ws, r.id).get("base").unwrap().0, "http://x");
}

#[test]
fn reading_the_request_does_not_change_it() {
    let o = run(Phase::Pre, "console.log(String(pm.request.url), pm.request.url.getPath(), pm.request.url.getHost(), pm.request.headers.get('x-A'), pm.request.method, pm.request.body.mode)");
    assert_eq!(logs(&o), ["{{base}}/u/:id?a=1 /u/:id {{base}} 1 POST raw"]);
    assert!(o.request.is_none());
    for url in ["https://h", "https://h/", "h//a/", "{{b}}?x", "h/p?a=1&&b=#f", ""] {
        let (ws, mut r) = workspace();
        r.url = url.into();
        let mut engine = Engine::new().unwrap();
        let job = ScriptJob::start(input(&ws, &r, &Session::default(), Phase::Pre, &["console.log(pm.request.url.toString())"]), engine.fetcher(&ws.settings), Arc::new(|| {}));
        assert_eq!(logs(&finish(&job)), [url]);
    }
}

#[test]
fn tests_and_assertions() {
    let o = run(
        Phase::Post,
        "pm.test('status', () => { pm.response.to.have.status(200); pm.response.to.be.ok; pm.expect(pm.response.code).to.be.oneOf([200, 201]); });
         const j = pm.response.json();
         pm.test('body', function () {
            pm.expect(j.token).to.be.a('string').and.equal('abc');
            pm.expect(j.items).to.have.lengthOf(3).and.include(2);
            pm.expect(j.items).to.have.length.above(2);
            pm.expect(j).to.have.property('user').that.is.an('object').with.property('name', 'Zé');
            pm.expect(j).to.have.nested.property('user.tags[0]', 'x');
            pm.expect(j.user).to.eql({name: 'Zé', tags: ['x']});
            pm.expect(j.user).to.have.all.keys('name', 'tags');
            pm.expect(j.nil).to.be.null; pm.expect(j.zz).to.not.exist;
            pm.expect(pm.response.responseTime).to.be.below(500);
            pm.expect(() => { throw new TypeError('boom') }).to.throw(TypeError, /boo/);
            pm.expect([3, 1]).to.have.members([1, 3]);
            pm.expect('abc').to.match(/b/).and.not.be.empty;
            pm.response.to.have.header('Content-Type', 'application/json');
            pm.response.to.have.jsonBody('user.name', 'Zé');
            pm.response.to.not.be.error;
         });
         pm.test('fails', () => pm.expect(j.token).to.equal('other'));
         pm.test('negated', () => pm.expect(j.items).to.not.include(2));
         pm.test('typo', () => pm.expect(1).to.be.okay);
         pm.test('status fails', () => pm.response.to.have.status(404));
         pm.test('async', async () => { await new Promise(r => setTimeout(r, 10)); pm.expect(1).to.equal(2); });
         pm.test('done', done => setTimeout(() => done(), 10));
         pm.test('never', done => {});
         pm.test.skip('later', () => {});
         tests['old style'] = responseCode.code === 200;",
    );
    assert_eq!(o.error, None);
    let got: Vec<_> = o.tests.iter().map(|t| (t.name.as_str(), t.status)).collect();
    use Status::*;
    assert_eq!(
        got,
        [
            ("status", Passed), ("body", Passed), ("fails", Failed), ("negated", Failed), ("typo", Failed),
            ("status fails", Failed), ("async", Failed), ("done", Passed), ("never", Failed), ("later", Skipped),
            ("old style", Passed),
        ],
        "{:#?}", o.tests
    );
    let error = |i: usize| o.tests[i].error.as_str();
    assert_eq!(error(2), "AssertionError: expected 'abc' to equal 'other' (line 20)");
    assert!(error(3).contains("expected [ 1, 2, 3 ] to not include 2"), "{}", error(3));
    assert!(error(4).contains("Unsupported assertion: .okay"));
    assert!(error(5).contains("expected response to have status 404, but got 200 OK"), "{}", error(5));
    assert!(error(6).contains("expected 1 to equal 2"));
}

#[test]
fn sends_other_requests() {
    let port = server();
    let o = run(
        Phase::Pre,
        &format!(
            "pm.environment.set('port', {port});
             pm.sendRequest({{
                url: 'http://127.0.0.1:{{{{port}}}}/login?x=1', method: 'POST',
                header: {{ 'X-Key': 'k' }}, body: {{ mode: 'raw', raw: {{ user: 'a' }} }},
             }}, (err, res) => {{
                pm.environment.set('token', res.json().token);
                console.log(err, res.code, res.status, res.json().got);
             }});
             const [a, b] = await Promise.all([1, 2].map(() => pm.sendRequest('http://127.0.0.1:{port}/')));
             console.log(a.code, b.json().token);
             try {{ await pm.sendRequest('http://127.0.0.1:1/'); }} catch (e) {{ console.log('refused', e.message.includes('refused')); }}"
        ),
    );
    assert_eq!(o.error, None);
    let all = logs(&o).join("\n");
    let lower = all.to_lowercase();
    assert!(lower.contains("null 201 created post /login?x=1 http/1.1"), "{all}");
    assert!(lower.contains("x-key: k") && lower.contains("content-type: application/json") && all.contains("{\"user\":\"a\"}"), "{all}");
    assert!(all.contains("201 t-9") && all.contains("refused true"), "{all}");
}

#[test]
fn errors_are_reported_with_the_line() {
    for (code, want) in [
        ("let a = 1;\nnope();", "ReferenceError: nope is not defined (line 2)"),
        ("let a = 1;\n\nlet b = ;", "(line 3)"),
        ("setTimeout(() => {\n null.x }, 1)", "(line 2)"),
        ("(async () => { throw new Error('lost') })()", "Error: lost"),
        ("pm.sendRequest('http://{{nope}}/')", "No value: nope"),
        ("pm.sendRequest({url: 'h', method: 'POST', body: {mode: 'file', file: {src: '/etc/passwd'}}})", "cannot send files"),
        ("pm.sendRequest({url: 'h', method: 'POST', body: {mode: 'formdata', formdata: [{key: 'f', type: 'file', src: '/etc/passwd'}]}})", "cannot send files"),
        ("pm.request.body = {mode: 'file', file: {src: '/etc/passwd'}}", "cannot choose files"),
        ("require('fs')", "not supported"),
        ("throw 'text'", "S: text"),
        ("const a = 'x'.repeat(2 ** 29); const l = []; for (;;) l.push(a + l.length)", ""),
    ] {
        let o = run(Phase::Pre, code);
        assert!(o.error.as_ref().is_some_and(|e| e.contains(want)), "{code}: {:?}", o.error);
    }
    let o = run(Phase::Pre, "pm.environment.set('a', 1); console.log('before'); boom()");
    assert_eq!(logs(&o), ["before"]);
}

#[test]
fn endless_scripts_stop() {
    let o = run(Phase::Pre, "while (true) {}");
    assert!(o.error.unwrap().contains("without pausing"));
    let (ws, r) = workspace();
    let mut engine = Engine::new().unwrap();
    for code in ["while (true) {}", "setInterval(() => {}, 5)", "const f = async () => { for (;;) await null }; f()"] {
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w = woke.clone();
        let job = ScriptJob::start(
            input(&ws, &r, &Session::default(), Phase::Pre, &[code]),
            engine.fetcher(&ws.settings),
            Arc::new(move || w.store(true, std::sync::atomic::Ordering::Relaxed)),
        );
        std::thread::sleep(Duration::from_millis(100));
        assert!(job.poll().is_none());
        drop(job);
        let start = Instant::now();
        while !woke.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(start.elapsed() < Duration::from_secs(3), "não parou: {code}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn skip_stops_everything() {
    let (ws, r) = workspace();
    let mut engine = Engine::new().unwrap();
    let job = ScriptJob::start(
        input(&ws, &r, &Session::default(), Phase::Pre, &["pm.execution.skipRequest(); console.log('no')", "console.log('no')"]),
        engine.fetcher(&ws.settings),
        Arc::new(|| {}),
    );
    let o = finish(&job);
    assert!(o.skip && o.error.is_none() && o.logs.is_empty(), "{o:?}");
}

#[test]
fn crypto_and_encodings() {
    let o = run(
        Phase::Pre,
        "console.log(CryptoJS.MD5('é').toString());
         console.log(CryptoJS.SHA256('abc').toString());
         console.log(CryptoJS.HmacSHA256('what do ya want for nothing?', 'Jefe').toString(CryptoJS.enc.Hex));
         console.log(CryptoJS.enc.Base64.stringify(CryptoJS.enc.Utf8.parse('olá')), CryptoJS.enc.Base64.parse('b2zDoQ==').toString(CryptoJS.enc.Utf8));
         console.log(btoa('user:pass'), atob('dXNlcjpwYXNz'));
         console.log(require('crypto-js').SHA1('abc') + '', require('uuid').v4().length);
         implicit = 1; console.log(implicit, typeof std, typeof os, {a: [1]}, undefined, null);",
    );
    assert_eq!(o.error, None);
    assert_eq!(
        logs(&o),
        [
            "66ddcd97cfdeabb2f6fb8a999b4bc76f",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            "b2zDoQ== olá",
            "dXNlcjpwYXNz user:pass",
            "a9993e364706816aba3e25717850c26c9cd0d89d 36",
            "1 undefined undefined {\n  \"a\": [\n    1\n  ]\n} undefined null",
        ]
    );
}

#[test]
fn folder_scripts_come_first() {
    let (mut ws, mut r) = workspace();
    r.scripts.pre = "c".into();
    let Node::Folder(root) = &mut ws.items[0] else { panic!() };
    root.scripts.pre = "a".into();
    let codes = |ws: &Workspace, r| sources(ws, r, Phase::Pre).into_iter().map(|s| s.code).collect::<Vec<_>>();
    assert_eq!(codes(&ws, &r), ["a", "c"]);
    ws.settings.run_scripts = false;
    assert!(codes(&ws, &r).is_empty());
}
