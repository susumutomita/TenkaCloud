const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const directory = process.argv[2];
if (!directory)
	throw new Error(
		"usage: node build/check-console-workspace.cjs BUNDLE_DIRECTORY",
	);
const { JSDOM } = require("jsdom");
const { transformSync } = require("esbuild");
const bundle = transformSync(
	readFileSync(path.join(directory, "console-ui.js"), "utf8"),
	{
		format: "iife",
		globalName: "consoleUnderTest",
	},
).code;
const tick = () => new Promise((resolve) => setTimeout(resolve, 30));
async function eventually(check, description) {
	for (let times = 0; times < 30; times++) {
		if (check()) return;
		await tick();
	}
	assert.fail(description);
}
const list = "/2015-03-31/functions";
const name = "keep-it-cold-controller";
const click = (window, element) =>
	element.dispatchEvent(
		new window.MouseEvent("click", {
			bubbles: true,
			cancelable: true,
			button: 0,
		}),
	);
test("real Simulator Home, Lambda, CloudWatch Logs, S3 permissions, and IAM key recovery share one workspace", async () => {
	const dom = new JSDOM('<html lang="ja"><div id="container"></div></html>', {
		url: "https://example.invalid/keep-it-cold/?lang=ja&mode=practice",
		runScripts: "outside-only",
		pretendToBeVisual: true,
	});
	const { window } = dom;
	window.matchMedia = (media) => ({
		matches: true,
		media,
		addListener() {},
		removeListener() {},
		addEventListener() {},
		removeEventListener() {},
	});
	window.ResizeObserver = class {
		observe() {}
		disconnect() {}
		unobserve() {}
	};
	window.IntersectionObserver = class {
		observe() {}
		disconnect() {}
		unobserve() {}
	};
	window.HTMLElement.prototype.scrollTo = function () {};
	window.HTMLElement.prototype.scrollIntoView = function () {};
	// jsdom does not implement Range layout needed by CodeMirror.
	window.Range.prototype.getClientRects = () => [];
	window.Range.prototype.getBoundingClientRect = () => new window.DOMRect();
	window.Response = Response;
	window.Headers = Headers;
	window.Request = Request;
	window.TextEncoder = TextEncoder;
	window.TextDecoder = TextDecoder;
	window.eval(bundle + "\nwindow.consoleUnderTest = consoleUnderTest;");
	const { document, location } = window;
	const href = location.href;
	const epoch = [];
	const group = "/tenkacloud/keep-it-cold";
    let events = [{timestamp:1,ingestionTime:1,message:"70 C."}];
    let trailReply = () => new Response("", {status:503});
    const trailEvent = (id, EventName, ip) => ({
        EventId:id, EventName, EventTime:1764558000, EventSource:"lambda.amazonaws.com", Username:"test-owner",
        AccessKeyId:"SIMK0000000000000001", Resources:[{ResourceName:"test-function"}],
        CloudTrailEvent:JSON.stringify({eventName:EventName,sourceIPAddress:ip,awsRegion:"ap-northeast-1"}),
    });
    let settle;
    const bucket = "tc-keep-it-cold-defense-browser-retained";
    let settings = Object.fromEntries(["BlockPublicAcls","IgnorePublicAcls","BlockPublicPolicy","RestrictPublicBuckets"].map(key=>[key,false]));
    const s3Requests = [];
    const iamRequests = [];
    const user = "test-owner";
    const key = "SIMK0000000000000001";
    const otherKey = "SIMK0000000000000002";
    const keyStates = new Map([[key, "Active"], [otherKey, "Active"]]);
    const xml = (action, result) => new Response(
        `<${action}Response xmlns="https://iam.amazonaws.com/doc/2010-05-08/">${result ? `<${action}Result>${result}</${action}Result>` : ""}</${action}Response>`,
        {headers:{"Content-Type":"application/xml"}},
    );
    const settingsXML = () => `<PublicAccessBlockConfiguration>${Object.entries(settings).map(([k,v])=>`<${k}>${v}</${k}>`).join("")}</PublicAccessBlockConfiguration>`;
	let aborted = false;
	// Hold the first typed operation across Home to catch accidental aborts/reloads.
	const unmount = window.consoleUnderTest.mountPracticeConsoleWorkspace(
		document.querySelector("#container"),
		null,
		() => {},
		(url, opts = {}) => {
            const { signal } = opts;
            if (url === "/practice/s3/buckets" || url.startsWith(`/${bucket}?`)) {
                return import("../console-contract.mjs").then(({consoleOperation}) => {
                    const op = consoleOperation(url, opts);
                    s3Requests.push(op.kind);
                    if (op.kind === "s3-list") return Response.json([bucket]);
                    if (op.kind === "s3-objects") return Response.json({count:1,names:["incident-report.txt"]});
                    if (op.kind === "s3-read") return new Response(settingsXML(), {headers:{"Content-Type":"application/xml"}});
                    if (op.kind === "s3-write") {
                        settings = op.block;
                        return new Response(null,{status:204});
                    }
                    assert.fail("Unexpected S3 request");
                });
            }
            if (url === "/") {
                if (opts.body instanceof window.URLSearchParams && opts.body.has("Action")) {
                    return import("../console-contract.mjs").then(({consoleOperation}) => {
                        const op = consoleOperation(url, {...opts, body:new URLSearchParams(opts.body.toString())});
                        iamRequests.push(op);
                        if (op.kind === "iam-list-users") return xml("ListUsers", `<Users><member><UserName>${user}</UserName><Arn>arn:aws:iam::000000000000:user/${user}</Arn></member></Users><IsTruncated>false</IsTruncated>`);
                        assert.equal(op.iam.userName, user);
                        if (op.kind === "iam-list-keys") {
                            const members = [...keyStates].map(([id,status]) => `<member><UserName>${user}</UserName><AccessKeyId>${id}</AccessKeyId><Status>${status}</Status><CreateDate>2026-01-01T00:00:00Z</CreateDate></member>`).join("");
                            return xml("ListAccessKeys", `<AccessKeyMetadata>${members}</AccessKeyMetadata><IsTruncated>false</IsTruncated>`);
                        }
                        assert.equal(op.kind, "iam-update-key");
                        assert.equal(op.iam.keyId, key);
                        assert.equal(op.iam.status, "Inactive");
                        keyStates.set(key, op.iam.status);
                        return xml("UpdateAccessKey", "");
                    });
                }
                const action=opts.headers["X-Amz-Target"];
                epoch.push(action);
                return import("../console-contract.mjs").then(({consoleOperation})=>{
                    const {kind}=consoleOperation(url,opts);
                    if (kind==="log-groups") return Response.json({logGroups:[{logGroupName:group,logGroupClass:"STANDARD",storedBytes:50}]});
                    if (kind==="log-streams") return Response.json({logStreams:[{logStreamName:"app.log"},{logStreamName:"aws-changes.log"}]});
                    if (kind==="log-app") return Response.json({events});
                    if (kind==="trail-events") {
                        const reply = trailReply();
                        if (!reply.ok) throw new Error("test read failure");
                        return reply;
                    }
                    assert.fail("Unexpected Logs request");
                });
            }
			epoch.push(url);
			if (url.endsWith("/configuration")) {
				return Promise.resolve(Response.json({
					FunctionName: name, Handler: "index.handler", RevisionId: "r1",
					Runtime: "python3.12", MemorySize: 128, Timeout: 3,
				}));
			}
			if (url.endsWith("/source")) {
				return Promise.resolve(Response.json({
					FunctionName: name, Handler: "index.handler", RevisionId: "r1",
					Source: "def handler(event, context):\n    return event\n", Path: "index.py",
				}));
			}
			return new Promise((resolve, reject) => {
				signal?.addEventListener("abort", () => {
					aborted = true;
					reject(Error("Early abort"));
				});
				settle = () =>
					resolve(Response.json({ Functions: [{ FunctionName: name }] }));
			});
		},
	);
	try {
		const home = () => document.querySelector("[data-practice-view=home]");
		const lambda = () => document.querySelector("[data-practice-view=lambda]");
		const homeResources = () =>
			[...home().querySelectorAll(".console-home-services a")].map(
				(e) => e.textContent,
			);
		await eventually(
			() => home()?.querySelector("h1")?.textContent === "コンソールのホーム",
			"Canonical Home heading not found",
		);
		assert.deepEqual(homeResources().sort(), ["CloudTrail", "CloudWatch", "IAM", "Lambda", "S3"]);
		assert.match(home().textContent, /実クラウドのリソース接続なし/);
		assert.equal(home().querySelector('[href="/_simulator/docs/"]'), null);
		assert.equal(lambda(), null);
		assert.deepEqual(epoch, []);
		assert.equal(location.href, href);
		const serviceButton = document.querySelector(
			'button[aria-label="サービス"]',
		);
		assert.ok(serviceButton, "canonical services button missing");
		click(window, serviceButton);
		await eventually(
			() => document.querySelector(".aws-service-panel-heading"),
			"canonical service menu missing",
		);
		const menuItems = [
			...document.querySelectorAll("#cloud-service-catalog [role=menuitem]"),
		];
		assert.equal(menuItems.length, 6);
		const labels=menuItems.map(item=>item.getAttribute("aria-label"));
    assert.ok(labels.includes("CloudWatch") && labels.includes("CloudTrail") && labels.includes("S3") && labels.includes("IAM"));
    click(window, menuItems.find(item=>item.getAttribute("aria-label")==="Lambda"));
		await eventually(
			() => epoch.length === 1,
			"first list request not observed",
		);
		assert.deepEqual(epoch, [list]);
		assert.equal(home().hidden, true);
		assert.equal(lambda().hidden, false);
		click(window, lambda().querySelector('[href="#/home"]'));
		await eventually(() => !home().hidden, "Home link did not show Home");
		assert.equal(lambda().hidden, true);
		assert.equal(aborted, false);
		settle();
		const serviceLink=(text)=>[...home().querySelectorAll(".console-home-services a")].find(e=>e.textContent===text);
        click(window, serviceLink("Lambda"));
		await eventually(
			() => lambda()?.textContent.includes(name),
			"Guest response not visible",
		);
		assert.equal(lambda().hidden, false);
		assert.deepEqual(epoch, [list]);
		assert.equal(location.href, href);
		const functionLink = [...lambda().querySelectorAll("a")].find(
			(element) => element.textContent === name,
		);
		assert.ok(functionLink, "Function row is not navigable");
		click(window, functionLink);
		await eventually(
			() => [...lambda().querySelectorAll("button")].some((b) => b.textContent === "デプロイ"),
			"Code built-in Deploy was not exposed",
		);
		const deploy = [...lambda().querySelectorAll("button")].filter(
			(b) => b.textContent === "デプロイ",
		);
		assert.equal(deploy.length, 1);
		assert.equal(deploy[0].disabled, true, "Unedited code must not enable deploy");
		assert.equal(lambda().querySelector('input[type="file"]'), null);
		assert.equal(epoch.length, 3);
		const logs=()=>document.querySelector("[data-practice-view=logs]");
        const link=(text)=>[...logs().querySelectorAll("a")].find(e=>e.textContent===text);
        click(window, lambda().querySelector('[href="#/home"]'));
        await eventually(()=>!home().hidden,"Home hidden after Lambda");
        click(window, serviceLink("CloudWatch"));
        await eventually(()=>logs() && link(group),"missing practice log group");
        assert.doesNotMatch(logs().textContent,/ロググループを作成/);
        click(window,link(group));
        await eventually(()=>link("app.log") && link("aws-changes.log"),"missing streams");
        assert.doesNotMatch(logs().textContent,/ロググループを削除|ログストリームを作成/);
        click(window,link("app.log"));
        await eventually(()=>logs().textContent.includes("70 C."),"missing initial event");
        assert.doesNotMatch(logs().textContent,/ログイベントを追加/);
        events=[...events,{timestamp:3,ingestionTime:3,message:"4 C."}];
        click(window,logs().querySelector('button[aria-label="CloudWatch Logs を更新"]'));
        await eventually(()=>logs().textContent.includes("4 C."),"refresh lost new event");
        assert.deepEqual(epoch.slice(3),["Logs_20140328.DescribeLogGroups","Logs_20140328.DescribeLogStreams","Logs_20140328.GetLogEvents","Logs_20140328.GetLogEvents"]);
        click(window,logs().querySelector('[href="#/home"]'));
        await eventually(()=>!home().hidden,"back to Home after Logs");

        const s3 = () => document.querySelector("[data-practice-view=s3]");
        const button = (scope, label) => [...scope.querySelectorAll("button")].find(el => el.textContent.trim() === label);
        const activeTab = label => [...s3().querySelectorAll('[role="tab"]')].find(el => el.textContent.trim() === label);
        click(window,serviceLink("S3"));
        await eventually(()=>s3()?.querySelector('a[href="#/s3/bucket"]'),"S3 bucket was not listed");
        click(window,s3().querySelector('a[href="#/s3/bucket"]'));
        await eventually(()=>activeTab("アクセス許可") && s3().textContent.includes("オブジェクト (1)") && s3().textContent.includes("incident-report.txt"),"Objects tab did not show the exercise evidence");
        click(window,activeTab("アクセス許可"));
        await eventually(()=>button(s3(),"編集") && !button(s3(),"編集").disabled,"S3 permissions were not loaded");
        click(window,button(s3(),"編集"));
        await eventually(()=>s3().querySelector('input[type="checkbox"]'),"S3 edit checkboxes missing");
        click(window,s3().querySelector('input[type="checkbox"]'));
        click(window,button(s3(),"変更を保存"));
        const storageDialog = () => [...document.querySelectorAll('[role="dialog"]')].find(el=>button(el,"確認"));
        await eventually(()=>storageDialog()?.querySelector("input"),"AWS confirmation dialog did not open");
        assert.equal(s3Requests.includes("s3-write"),false);
        const dialog = storageDialog();
        const confirm = dialog.querySelector("input");
        Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype,"value").set.call(confirm,"confirm");
        confirm.dispatchEvent(new window.Event("input",{bubbles:true}));
        await tick();
        click(window,button(dialog,"確認"));
        await eventually(()=>s3Requests.includes("s3-write") && Object.values(settings).every(Boolean),"S3 editor did not persist all four settings");
        assert.deepEqual(s3Requests,["s3-list","s3-objects","s3-read","s3-write"]);
        await eventually(()=>!activeTab("オブジェクト").disabled,"permissions save did not complete");
        click(window,activeTab("オブジェクト"));
        await eventually(()=>activeTab("オブジェクト").getAttribute("aria-selected")==="true","Objects tab did not reopen");
        click(window,activeTab("アクセス許可"));
        await eventually(()=>s3Requests.at(-1)==="s3-read" && s3().textContent.includes("On"),"saved block flags were not read back");
        assert.deepEqual(s3Requests,["s3-list","s3-objects","s3-read","s3-write","s3-read"]);
        assert.equal(location.href,href);
        click(window,s3().querySelector('[href="#/home"]'));
        await eventually(()=>!home().hidden,"Home did not reopen after S3");
        click(window,serviceLink("IAM"));
        const iam = () => document.querySelector("[data-practice-view=iam]");
        await eventually(()=>iam() && button(iam(),user),"IAM users did not load");
        click(window,button(iam(),user));
        const row = id => [...iam().querySelectorAll("tbody tr")].find(el=>el.textContent.includes(id));
        await eventually(()=>row(key) && row(otherKey),"IAM did not list both keys");
        click(window,button(row(key),"無効化"));
        await eventually(()=>row(key) && button(row(key),"有効化"),"Saved target key was not read back");
        assert.ok(button(row(otherKey),"無効化"),"Unrelated key must stay active");
        assert.deepEqual(iamRequests.map(op=>op.kind),["iam-list-users","iam-list-keys","iam-update-key","iam-list-keys"]);
        click(window,iam().querySelector('[href="#/home"]'));
        await eventually(()=>!home().hidden,"Home did not reopen after IAM");
        const beforeTrail = epoch.length;
        click(window,serviceLink("CloudTrail"));
        const trail = () => document.querySelector("[data-practice-view=cloudtrail]");
        const refreshTrail = () => click(window,trail().querySelector('button[aria-label="イベント履歴を更新"]'));
        await eventually(()=>trail()?.textContent.includes("test read failure"),"trail failure not shown");
        assert.match(trail().textContent,/イベントが無いという意味ではありません/);
        assert.match(trail().textContent,/まだ読み込めていません/);
        assert.doesNotMatch(trail().textContent,/0件/);
        assert.match(trail().textContent,/データイベント/);
        trailReply = () => Response.json({Events:[trailEvent("e2","PutParameter","203.0.113.77"),trailEvent("e1","UpdateFunctionCode20150331v2","203.0.113.77")],NextToken:"older"});
        refreshTrail();
        await eventually(()=>button(trail(),"PutParameter"),"trail events missing after refresh");
        assert.match(trail().textContent,/2025-12-01T03:00:00Z/);
        assert.match(trail().textContent,/これより古いイベントがあります/);
        assert.doesNotMatch(trail().textContent,/読み込めませんでした/);
        click(window,button(trail(),"PutParameter"));
        await eventually(()=>trail().textContent.includes("203.0.113.77"),"event detail missing");
        assert.match(trail().textContent,/SIMK0000000000000001/);
        click(window,trail().querySelector('[href="#/cloudtrail"]'));
        await eventually(()=>button(trail(),"UpdateFunctionCode20150331v2"),"event list did not reopen");
        trailReply = () => Response.json({Events:[]});
        refreshTrail();
        await eventually(()=>trail().textContent.includes("管理イベントの記録は0件です"),"empty history not distinct");
        assert.equal(epoch.length,beforeTrail+3);
        assert.equal(document.documentElement.lang, "ja");
        const reference = document.querySelector('a[href="/keep-it-cold/api-reference.html#ja"]');
        assert.ok(reference, "embedded API reference must not link to the local server route");
        assert.equal(reference.target, "_blank");
		assert.equal(
			window.localStorage.getItem("tenkacloud-simulator-locale"),
			null,
		);
	} finally {
		unmount();
		window.close();
	}
});
