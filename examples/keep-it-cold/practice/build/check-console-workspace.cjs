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
test("real Simulator Home and service menu expose Lambda and CloudWatch Logs, retaining in-flight reads and current URL", async () => {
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
    let settle;
	let aborted = false;
	// Hold the first typed operation across Home to catch accidental aborts/reloads.
	const unmount = window.consoleUnderTest.mountPracticeConsoleWorkspace(
		document.querySelector("#container"),
		null,
		() => {},
		(url, opts = {}) => {
            const { signal } = opts;
            if (url === "/") {
                const action=opts.headers["X-Amz-Target"];
                epoch.push(action);
                return import("../console-contract.mjs").then(({consoleOperation})=>{
                    const {kind}=consoleOperation(url,opts);
                    if (kind==="log-groups") return Response.json({logGroups:[{logGroupName:group,logGroupClass:"STANDARD",storedBytes:50}]});
                    if (kind==="log-streams") return Response.json({logStreams:[{logStreamName:"app.log"},{logStreamName:"aws-changes.log"}]});
                    if (kind==="log-app") return Response.json({events});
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
		assert.deepEqual(homeResources().sort(), ["CloudWatch", "Lambda"]);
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
		assert.equal(menuItems.length, 3);
		assert.equal(menuItems[1].getAttribute("aria-label"), "CloudWatch");
		assert.equal(menuItems[2].getAttribute("aria-label"), "Lambda");
		click(window, menuItems[2]);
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
        assert.equal(location.href,href);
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
