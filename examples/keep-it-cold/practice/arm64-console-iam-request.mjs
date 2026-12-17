// Keep the stock IAM Query client, but never pass its URL, query, headers
// or a selectable identity to the guest. IDs here are inert Simulator metadata.
const user = "tc-keep-it-cold-operations";
const readActions = new Set(["iam-roles", "iam-users", "iam-keys"]);

export function isIAMAction(action) {
  return typeof action === "string" &&
    (readActions.has(action) || /^iam-deactivate:SIMK[A-F0-9]{16}$/.test(action));
}

// undefined: another service; null: a refused IAM operation. In particular
// the stock console's reverse toggle cannot reactivate an inactive key.
export function iamAction(path, options = {}) {
  const headers = new Headers(options.headers);
  if (headers.get("X-Simulator-Service") !== "iam") return undefined;
  if (path !== "/" || options.method !== "POST" ||
      headers.get("Content-Type") !== "application/x-www-form-urlencoded" ||
      (headers.has("X-Simulator-Principal") &&
        headers.get("X-Simulator-Principal") !== "fridge-participant")) return null;
  for (const name of headers.keys()) {
    if (!["content-type", "x-simulator-service", "x-simulator-principal"].includes(name)) return null;
  }

  // The console runs in another frame. Its URLSearchParams has a different
  // constructor, so check the native brand rather than using instanceof.
  let body;
  try {
    body = URLSearchParams.prototype.toString.call(options.body);
  } catch {
    return null;
  }
  if (body.length > 512) return null;
  return iamActionForFields(new URLSearchParams(body));
}

function iamActionForFields(fields) {
  if (fields.get("Version") !== "2010-05-08") return null;
  const action = fields.get("Action");
  // size counts duplicate parameters; all accepted fields must occur once.
  if (fields.size === 3 && fields.get("MaxItems") === "100") {
    if (action === "ListRoles") return "iam-roles";
    if (action === "ListUsers") return "iam-users";
  }
  if (fields.get("UserName") !== user) return null;
  if (action === "ListAccessKeys" && fields.size === 4 && fields.get("MaxItems") === "100") {
    return "iam-keys";
  }
  if (action !== "UpdateAccessKey" || fields.size !== 5 || fields.get("Status") !== "Inactive") {
    return null;
  }
  const command = "iam-deactivate:" + fields.get("AccessKeyId");
  return isIAMAction(command) ? command : null;
}
