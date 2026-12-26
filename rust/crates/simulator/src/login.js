const code = new URLSearchParams(location.hash.slice(1)).get("handoff");
history.replaceState(null, "", location.pathname);
if (code) {
  const form = document.createElement("form");
  const field = document.createElement("input");
  form.method = "post";
  field.type = "hidden";
  field.name = "handoff";
  field.value = code;
  form.append(field);
  document.body.append(form);
  form.submit();
}
