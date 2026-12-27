//! The pages, arranged as in the console of AWS, so that its steps work here too: home, Systems
//! Manager, Parameter Store, the parameter. What does not work here has no button.

use tenkacloud_core::js::iso;
use tenkacloud_https::message::Request;

use crate::access::ACCOUNT;
use crate::ssm::{Parameter, parameter_arn};
use crate::xml::{element, escape};

pub(super) const HOME: &str = "/_simulator/console";
pub(super) const STORE: &str = "/_simulator/console/parameters";
pub(super) const PARAMETER: &str = "/_simulator/console/parameter";
pub(super) const EDIT: &str = "/_simulator/console/parameter/edit";

const NAME: &str = "TenkaCloud Simulator";
const SERVICE: &str = "Systems Manager";
/// What people look for when they want the service, in lower case.
const NAMES: [&str; 4] = [
    "aws systems manager",
    "ssm",
    "parameter store",
    "パラメータストア",
];

const GRID: &str = "<svg viewBox=\"0 0 18 18\" aria-hidden=\"true\"><path d=\"M0 0h4v4H0zm7 0h4v4H7zm7 0h4v4h-4zM0 7h4v4H0zm7 0h4v4H7zm7 0h4v4h-4zM0 14h4v4H0zm7 0h4v4H7zm7 0h4v4h-4z\"/></svg>";
const LENS: &str = "<svg class=\"drawn\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"10\" cy=\"10\" r=\"6\"/><path d=\"m15 15 5 5\"/></svg>";
const PERSON: &str = "<svg class=\"drawn\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"12\" cy=\"7\" r=\"4\"/><path d=\"M4 21v-2a5 5 0 0 1 5-5h6a5 5 0 0 1 5 5v2\"/></svg>";
const GEAR: &str = "<svg class=\"drawn\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"m12 3 3 3 4 1 1 4-2 3-1 5-4 1-3-3-4-1-1-4 2-3 1-4 4-1Zm0 5a4 4 0 1 0 0 8 4 4 0 0 0 0-8\"/></svg>";

/// Who looks at a page, and how.
#[derive(Clone, Copy)]
pub(super) struct Reader<'a> {
    pub japanese: bool,
    pub region: &'a str,
    /// The role session that the page acts as.
    pub arn: &'a str,
}

/// Whether the browser prefers Japanese. Everybody else reads English.
pub(super) fn japanese(request: &Request) -> bool {
    let languages = request.header_value("accept-language");
    languages.is_some_and(|languages| languages.starts_with("ja"))
}

fn document(japanese: bool, bar: &str, body: &str) -> String {
    let language = if japanese { "ja" } else { "en" };
    format!(
        "<!doctype html><html lang=\"{language}\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{NAME}</title>\
         <link rel=\"stylesheet\" href=\"/_simulator/console.css\">\
         <header><a class=\"brand\" href=\"{HOME}\">{NAME}</a>{bar}</header>{body}</html>"
    )
}

/// The code comes after `#`, so that no server or log ever sees it in an address.
pub(super) fn login(japanese: bool) -> String {
    let told = |ja, en| if japanese { ja } else { en };
    let body = format!(
        "<main>{}{}</main><script src=\"/_simulator/login.js\"></script>",
        element("h1", told("サインイン", "Sign in")),
        element(
            "p",
            told("コンソールを開いています。", "The console is opening.")
        ),
    );
    document(japanese, "", &body)
}

pub(super) fn refused(code: &str, message: &str) -> String {
    let body = format!(
        "<main><div class=\"alert\" role=\"alert\">{}{}</div>\
         <p><a href=\"{HOME}\">Console Home / コンソールのホーム</a></p></main>",
        element("h1", code),
        element("p", message)
    );
    document(false, "", &body)
}

fn cell(name: &str, value: &str) -> String {
    format!("<div>{}{}</div>", element("dt", name), element("dd", value))
}

impl Reader<'_> {
    fn told<'t>(&self, japanese: &'t str, english: &'t str) -> &'t str {
        if self.japanese { japanese } else { english }
    }

    fn store(&self) -> &'static str {
        if self.japanese {
            "パラメータストア"
        } else {
            "Parameter Store"
        }
    }

    fn page(&self, search: &str, body: &str) -> String {
        let role = self.arn.split('/').nth(1).unwrap_or(self.arn);
        let services = self.told("サービス", "Services");
        let bar = format!(
            "<button popovertarget=\"services\" aria-label=\"{services}\" title=\"{services}\">{GRID}</button>\
             <nav id=\"services\" popover aria-label=\"{services}\">{}<a href=\"{STORE}\"><strong>{SERVICE}</strong>{}</a></nav>\
             <form role=\"search\" action=\"{HOME}\">{LENS}<input type=\"search\" name=\"service\" value=\"{}\" \
             aria-label=\"{services}\" placeholder=\"{}\"></form>\
             <span class=\"region\" title=\"{}\">{}</span>\
             <button class=\"who\" popovertarget=\"account\">{PERSON}{}</button>\
             <dl id=\"account\" popover>{}{}</dl>",
            element("h2", self.told("すべてのサービス", "All services")),
            element("span", self.store()),
            escape(search),
            self.told("サービス名", "Service name"),
            self.told("リージョン", "Region"),
            escape(self.region),
            element("span", role),
            cell(self.told("アカウント ID", "Account ID"), ACCOUNT),
            cell(self.told("ロールのセッション", "Role session"), self.arn),
        );
        document(self.japanese, &bar, body)
    }

    /// `search` is what was typed into the field for services.
    pub fn home(&self, search: &str) -> String {
        let wanted = search.trim().to_lowercase();
        let found = NAMES.iter().any(|name| name.contains(&wanted));
        let services = if found {
            format!(
                "<a class=\"service\" href=\"{STORE}\"><i>{GEAR}</i>{SERVICE}</a>{}",
                element("p", self.store())
            )
        } else {
            let none = self.told(
                "この名前のサービスは、この環境にありません。",
                "This environment has no service with this name.",
            );
            element("p", none)
        };
        let body = format!(
            "<main>{}<div class=\"cards\"><section class=\"card\"><h2>{} <small>({})</small></h2>{services}</section>\
             <section class=\"card\">{}<dl>{}{}{}</dl></section></div></main>",
            element("h1", self.told("コンソールのホーム", "Console Home")),
            self.told("使用できるサービス", "Available services"),
            u8::from(found),
            element("h2", self.told("ローカル環境", "Local environment")),
            cell(self.told("リージョン", "Region"), self.region),
            cell(
                self.told("接続先", "Connection"),
                self.told("ローカルのシミュレーター", "Local simulator")
            ),
            cell(
                self.told("AWS のリソース", "AWS resources"),
                self.told("接続していません", "Not connected")
            ),
        );
        self.page(search, &body)
    }

    /// A page of Parameter Store below `way`, the pages that lead to it.
    fn inside(&self, way: &[(&str, &str)], here: &str, body: &str) -> String {
        let link = |(name, to): &(&str, &str)| format!("<a href=\"{to}\">{}</a>", escape(name));
        let home = (self.told("コンソールのホーム", "Console Home"), HOME);
        let way: String = std::iter::once(&home).chain(way).map(link).collect();
        let body = format!(
            "<div class=\"service-page\"><nav class=\"side\">{}<a href=\"{STORE}\" aria-current=\"page\">{}</a></nav>\
             <main><nav class=\"way\">{way}{}</nav>{body}</main></div>",
            element("h2", SERVICE),
            self.store(),
            element("span", here),
        );
        self.page("", &body)
    }

    pub fn list(&self, parameter: Option<&Parameter>) -> String {
        let row = |found: &Parameter| {
            format!(
                "<tr><td><a href=\"{PARAMETER}\">{}</a></td><td>Standard</td>{}<td>text</td>{}</tr>",
                escape(&found.name),
                element("td", &found.kind),
                element("td", &moment(found.modified)),
            )
        };
        let none = || {
            let none = self.told("パラメータがありません", "No parameters");
            format!("<tr><td colspan=\"5\">{none}</td></tr>")
        };
        let columns = [
            self.told("名前", "Name"),
            self.told("利用枠", "Tier"),
            self.told("種類", "Type"),
            self.told("データ型", "Data type"),
            self.told("最終変更日", "Last modified date"),
        ];
        let body = format!(
            "{}<h2>{} <small>({})</small></h2>{}<div class=\"table\"><table><thead><tr>{}</tr></thead><tbody>{}</tbody></table></div>",
            element("h1", self.store()),
            self.told("マイパラメータ", "My parameters"),
            u8::from(parameter.is_some()),
            element(
                "p",
                self.told(
                    "名前を選択すると、値を確認できます。",
                    "Select a name to read its value."
                )
            ),
            columns.map(|column| element("th", column)).concat(),
            parameter.map_or_else(none, row),
        );
        self.inside(&[(SERVICE, STORE)], self.store(), &body)
    }

    pub fn detail(&self, found: &Parameter) -> String {
        let cells = [
            cell(self.told("名前", "Name"), &found.name),
            cell("ARN", &parameter_arn(self.region, &found.name)),
            cell(self.told("種類", "Type"), &found.kind),
            cell(
                self.told("バージョン", "Version"),
                &found.version.to_string(),
            ),
            cell(self.told("利用枠", "Tier"), "Standard"),
            cell(self.told("データ型", "Data type"), "text"),
            cell(self.told("説明", "Description"), &found.description),
            cell(
                self.told("最終変更日", "Last modified date"),
                &moment(found.modified),
            ),
        ];
        let body = format!(
            "<div class=\"title\">{}<a class=\"button\" href=\"{EDIT}\">{}</a></div>\
             <section class=\"card\">{}<dl class=\"pairs\">{}</dl>{}</section>",
            element("h1", &found.name),
            self.told("編集", "Edit"),
            element("h2", self.told("パラメータの詳細", "Parameter details")),
            cells.concat(),
            self.value(&found.value, "readonly"),
        );
        self.inside(
            &[(SERVICE, STORE), (self.store(), STORE)],
            &found.name,
            &body,
        )
    }

    pub fn edit(&self, found: &Parameter) -> String {
        let title = self.told("パラメータを編集", "Edit parameter");
        let body = format!(
            "{}<form method=\"post\"><section class=\"card\">{}<dl class=\"pairs\">{}{}</dl>{}</section>\
             <div class=\"actions\"><a class=\"button plain\" href=\"{PARAMETER}\">{}</a><button class=\"button primary\">{}</button></div></form>",
            element("h1", title),
            element("h2", self.told("パラメータの詳細", "Parameter details")),
            cell(self.told("名前", "Name"), &found.name),
            cell(self.told("種類", "Type"), &found.kind),
            self.value(&found.value, "name=\"value\""),
            self.told("キャンセル", "Cancel"),
            self.told("変更を保存", "Save changes"),
        );
        let way = [
            (SERVICE, STORE),
            (self.store(), STORE),
            (found.name.as_str(), PARAMETER),
        ];
        self.inside(&way, title, &body)
    }

    /// HTML drops the first line break of a text area, so one is written before the text.
    fn value(&self, value: &str, attribute: &str) -> String {
        format!(
            "<label for=\"value\">{}</label>\
             <textarea id=\"value\" rows=\"4\" spellcheck=\"false\" {attribute}>\n{}</textarea>",
            self.told("値", "Value"),
            escape(value)
        )
    }
}

fn moment(milliseconds: i64) -> String {
    let moment = iso(milliseconds);
    format!("{} {} UTC", &moment[..10], &moment[11..19])
}
