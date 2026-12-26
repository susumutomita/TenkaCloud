import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { AuthProvider, type AuthState, type TokenSet, useAuth } from "../src/auth/AuthProvider";

const TOKENS: TokenSet = {
  idToken: "id",
  accessToken: "ac",
  refreshToken: "rf",
  expiresAt: Date.now() + 60 * 60 * 1000,
};

let auth: AuthState;
function Probe() {
  auth = useAuth();
  return <span>{auth.tokens ? "signed in" : "signed out"}</span>;
}

it("keeps the tokens in memory and forgets them before the session ends on the server", async () => {
  const save = vi.spyOn(Storage.prototype, "setItem");
  const signOut = vi.fn().mockResolvedValue(undefined);
  render(
    <AuthProvider signOut={signOut}>
      <Probe />
    </AuthProvider>,
  );
  expect(screen.getByText("signed out")).toBeInTheDocument();
  act(() => auth.setTokens(TOKENS));
  expect(screen.getByText("signed in")).toBeInTheDocument();
  expect(save).not.toHaveBeenCalled();
  expect(signOut).not.toHaveBeenCalled();
  act(() => auth.logout());
  expect(screen.getByText("signed out")).toBeInTheDocument();
  expect(signOut).toHaveBeenCalledExactlyOnceWith(TOKENS);
  save.mockRestore();
});

it("should throw when used outside an AuthProvider", () => {
  const spy = vi.spyOn(console, "error").mockImplementation(() => {});
  expect(() => render(<Probe />)).toThrow("useAuth must be used inside <AuthProvider>");
  spy.mockRestore();
});
