import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { CodeTextarea } from "./CodeTextarea";

function Harness({ initial }: { readonly initial: string }) {
  const [value, setValue] = useState(initial);
  return (
    <>
      <CodeTextarea value={value} onChange={setValue} rows={8} />
      <button type="button">after</button>
    </>
  );
}

async function setup(initial: string) {
  const user = userEvent.setup();
  render(<Harness initial={initial} />);
  const field = screen.getByRole("textbox") as HTMLTextAreaElement;
  await user.click(field);
  return { user, field };
}

function place(field: HTMLTextAreaElement, start: number, end = start) {
  field.setSelectionRange(start, end);
}

describe("CodeTextarea", () => {
  it("indents at the caret instead of moving focus", async () => {
    const { user, field } = await setup("def f():\npass");
    place(field, field.value.indexOf("pass"));
    await user.keyboard("{Tab}");
    expect(field.value).toBe("def f():\n    pass");
    expect(field).toHaveFocus();
  });

  // The selection is the whole text, only its end, or the first N characters.
  it.each<[string, string, "all" | "end" | number, string, string]>([
    [
      "indents every line the selection touches",
      "a = 1\nb = 2",
      "all",
      "{Tab}",
      "    a = 1\n    b = 2",
    ],
    [
      "outdents with Shift+Tab and stops at the margin",
      "    a = 1\n  b = 2",
      "all",
      "{Shift>}{Tab}{/Shift}",
      "a = 1\nb = 2",
    ],
    [
      "keeps blank lines out of the comment toggle",
      "a = 1\n\nb = 2",
      "all",
      "{Control>}/{/Control}",
      "# a = 1\n\n# b = 2",
    ],
    ["carries the indentation to the next line", "    a = 1", "end", "{Enter}", "    a = 1\n    "],
    ["deepens the indentation after a colon", "def f():", "end", "{Enter}", "def f():\n    "],
    ["leaves an all-blank selection alone", "\n\n", "all", "{Control>}/{/Control}", "\n\n"],
    [
      "uncomments a bare # with no following space",
      "#a = 1",
      "all",
      "{Control>}/{/Control}",
      "a = 1",
    ],
    [
      "comments the last line when the file has no trailing newline",
      "a = 1",
      "end",
      "{Control>}/{/Control}",
      "# a = 1",
    ],
    [
      "leaves Shift+Enter to the browser, so the new line is not indented",
      "    a = 1",
      "end",
      "{Shift>}{Enter}{/Shift}",
      "    a = 1\n",
    ],
    [
      "comments only the lines the selection reaches",
      "a = 1\nb = 2",
      3,
      "{Control>}/{/Control}",
      "# a = 1\nb = 2",
    ],
    ["toggles comments with Meta as well as Control", "a = 1", "all", "{Meta>}/{/Meta}", "# a = 1"],
  ])("%s", async (_name, text, selection, keys, expected) => {
    const { user, field } = await setup(text);
    const end = typeof selection === "number" ? selection : field.value.length;
    place(field, selection === "end" ? end : 0, end);
    await user.keyboard(keys);
    expect(field.value).toBe(expected);
  });

  it("releases focus when Escape arms the next Tab", async () => {
    const { user, field } = await setup("a = 1");
    place(field, 5);
    await user.keyboard("{Escape}{Tab}");
    expect(field.value).toBe("a = 1");
    expect(screen.getByRole("button", { name: "after" })).toHaveFocus();
  });

  it("comments and uncomments the touched lines", async () => {
    const { user, field } = await setup("    a = 1\n    b = 2");
    place(field, 0, field.value.length);
    await user.keyboard("{Control>}/{/Control}");
    expect(field.value).toBe("    # a = 1\n    # b = 2");
    place(field, 0, field.value.length);
    await user.keyboard("{Control>}/{/Control}");
    expect(field.value).toBe("    a = 1\n    b = 2");
  });

  it("still types normal characters", async () => {
    const { user, field } = await setup("");
    await user.keyboard("x = 1");
    expect(field.value).toBe("x = 1");
  });

  it("does nothing while disabled", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<CodeTextarea value="a = 1" onChange={onChange} rows={4} disabled />);
    const field = screen.getByRole("textbox") as HTMLTextAreaElement;
    field.focus();
    await user.keyboard("{Tab}");
    expect(field.value).toBe("a = 1");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("disarms Escape when the next key is not Tab", async () => {
    const { user, field } = await setup("a = 1");
    place(field, field.value.length);
    await user.keyboard("{Escape}b");
    place(field, field.value.length);
    await user.keyboard("{Tab}");
    expect(field.value).toBe("a = 1b    ");
  });
});
