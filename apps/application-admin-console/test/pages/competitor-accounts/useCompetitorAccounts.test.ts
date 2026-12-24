import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppConfig } from "../../../src/config";
import { useCompetitorAccounts } from "../../../src/pages/competitor-accounts/useCompetitorAccounts";

/**
 * Issue: Competitor Accounts 管理 hook。 useApiClient + list/verify/delete client を mock し、
 * mount-time reload / verify / remove の success・error・null-client 経路と inFlight 遷移を
 * renderHook で pin する。 friendly-error は実物 (pure) を使う。
 */
const { mockUseApiClient, mockList, mockVerify, mockDelete } = vi.hoisted(() => ({
  mockUseApiClient: vi.fn(),
  mockList: vi.fn(),
  mockVerify: vi.fn(),
  mockDelete: vi.fn(),
}));

// useApiClient だけ差し替え、 ApiError 等 (friendly-error が instanceof で使う) は実物を残す。
vi.mock("../../../src/api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../src/api/client")>();
  return { ...actual, useApiClient: mockUseApiClient };
});
vi.mock("../../../src/api/competitor-accounts-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../src/api/competitor-accounts-client")>()),
  listCompetitorAccounts: mockList,
  verifyCompetitorAccount: mockVerify,
  deleteCompetitorAccount: mockDelete,
}));

const config = {} as AppConfig;
const FAKE_CLIENT = { get: vi.fn(), post: vi.fn(), del: vi.fn(), cloudOrganizerRole: "Admin" };
const READ_ONLY_CLIENT = {
  get: vi.fn(),
  post: vi.fn(),
  del: vi.fn(),
  tenantAccess: { role: "viewer", canMutateTenant: false },
};
const ITEMS = [{ awsAccountId: "111122223333", status: "verified" }];

afterEach(() => vi.clearAllMocks());

describe("useCompetitorAccounts", () => {
  it("should load the account list on mount when a client is available", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    expect(result.current.items).toEqual(ITEMS);
    expect(result.current.error).toBeNull();
  });

  it("should surface a friendly error when the initial load fails", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockRejectedValue(new Error("boom"));

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.error).not.toBeNull());
    expect(result.current.error?.title).toBe("boom");
    expect(result.current.items).toBeNull();
  });

  it("should not call any client function when no API client is available", async () => {
    mockUseApiClient.mockReturnValue(null);

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await act(async () => {
      await result.current.reload();
      await result.current.verify("111122223333");
      await result.current.remove("111122223333");
    });
    expect(result.current.items).toBeNull();
    expect(mockList).not.toHaveBeenCalled();
    expect(mockVerify).not.toHaveBeenCalled();
    expect(mockDelete).not.toHaveBeenCalled();
  });

  it("should load but no-op mutating calls for a read-only viewer", async () => {
    mockUseApiClient.mockReturnValue(READ_ONLY_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    expect(result.current.canMutateTenant).toBe(false);

    await act(async () => {
      await result.current.verify("111122223333");
      await result.current.remove("111122223333");
    });
    expect(mockVerify).not.toHaveBeenCalled();
    expect(mockDelete).not.toHaveBeenCalled();
  });

  it("should verify an account and reload, clearing verifyInFlight afterward", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    // 実 API (verifyCompetitorAccount) は更新後の CompetitorAccountSummary を返す。
    mockVerify.mockResolvedValue({ awsAccountId: "111122223333", verified: true });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    await act(async () => {
      await result.current.verify("111122223333");
    });
    expect(mockVerify).toHaveBeenCalledWith(FAKE_CLIENT, "111122223333");
    // reload (mount) + reload (after verify) = 2 回。
    expect(mockList).toHaveBeenCalledTimes(2);
    expect(result.current.verifyInFlight).toBeNull();
    // Issue #2696: trust 検証成功の signal (= Lite drill チェックポイント表示に使う)。
    expect(result.current.lastVerified?.awsAccountId).toBe("111122223333");
  });

  it("should not raise the lastVerified signal when the API reports verified=false (#2696)", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    mockVerify.mockResolvedValue({ awsAccountId: "111122223333", verified: false });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    await act(async () => {
      await result.current.verify("111122223333");
    });
    expect(result.current.lastVerified).toBeNull();
  });

  it("should let the caller dismiss the lastVerified signal (#2696)", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    mockVerify.mockResolvedValue({ awsAccountId: "111122223333", verified: true });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    await act(async () => {
      await result.current.verify("111122223333");
    });
    expect(result.current.lastVerified).not.toBeNull();
    act(() => {
      result.current.clearLastVerified();
    });
    expect(result.current.lastVerified).toBeNull();
  });

  it("should record a friendly error and clear verifyInFlight when verify fails", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    mockVerify
      .mockResolvedValueOnce({ awsAccountId: "111122223333", verified: true })
      .mockRejectedValueOnce(new Error("verify failed"));

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    // 1 回目の成功で lastVerified が立ち、 2 回目の失敗で下りる (= 古い成功表示を残さない)。
    await act(async () => {
      await result.current.verify("111122223333");
    });
    expect(result.current.lastVerified).not.toBeNull();

    await act(async () => {
      await result.current.verify("111122223333");
    });
    expect(result.current.error?.title).toBe("verify failed");
    expect(result.current.verifyInFlight).toBeNull();
    expect(result.current.lastVerified).toBeNull();
  });

  it("should delete an account and reload, clearing deleteInFlight afterward", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    mockDelete.mockResolvedValue(undefined);

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    await act(async () => {
      await result.current.remove("111122223333");
    });
    expect(mockDelete).toHaveBeenCalledWith(FAKE_CLIENT, "111122223333");
    expect(mockList).toHaveBeenCalledTimes(2);
    expect(result.current.deleteInFlight).toBe(false);
  });

  it("should record a friendly error and clear deleteInFlight when delete fails", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: ITEMS });
    mockDelete.mockRejectedValue(new Error("delete failed"));

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());

    await act(async () => {
      await result.current.remove("111122223333");
    });
    expect(result.current.error?.title).toBe("delete failed");
    expect(result.current.deleteInFlight).toBe(false);
  });
});

/**
 * Bulk verify exists because a bulk import leaves a screenful of unverified
 * rows behind. It drives the existing one-account endpoint rather than a new
 * bulk one: a Lambda looping N AssumeRole calls grows with N and, on timeout,
 * leaves no record of how far it got, while driving it here shows progress and
 * survives a row that fails.
 */
describe("useCompetitorAccounts verifyAll", () => {
  const unverified = [
    { awsAccountId: "111111111111", verified: false },
    { awsAccountId: "222222222222", verified: true },
    { awsAccountId: "333333333333", verified: false },
  ];

  it("should verify only the unverified rows, one at a time", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: unverified });
    mockVerify.mockResolvedValue({ awsAccountId: "111111111111", verified: true });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    await act(async () => {
      await result.current.verifyAll();
    });

    expect(mockVerify.mock.calls.map(([, id]) => id)).toEqual(["111111111111", "333333333333"]);
    expect(result.current.verifyAllProgress).toBeNull();
  });

  it("should keep going when one row fails and surface the failure", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: unverified });
    mockVerify
      .mockRejectedValueOnce(new Error("AssumeRole denied"))
      .mockResolvedValueOnce({ awsAccountId: "333333333333", verified: true });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    await act(async () => {
      await result.current.verifyAll();
    });

    // The second unverified row was still attempted after the first threw.
    expect(mockVerify.mock.calls).toHaveLength(2);
    expect(result.current.error).not.toBeNull();
  });

  it("should clear a previous error when every row verified", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: unverified });
    mockVerify.mockResolvedValue({ awsAccountId: "111111111111", verified: true });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    await act(async () => {
      await result.current.verifyAll();
    });
    expect(result.current.error).toBeNull();
  });

  it("should do nothing when there is nothing left to verify", async () => {
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockResolvedValue({ items: [{ awsAccountId: "222222222222", verified: true }] });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    await act(async () => {
      await result.current.verifyAll();
    });

    expect(mockVerify).not.toHaveBeenCalled();
    expect(result.current.verifyAllProgress).toBeNull();
  });

  it("should do nothing before the list has loaded", async () => {
    // `items` is null until the first reload resolves; verifyAll must not treat
    // that as "nothing to verify happened to succeed".
    mockUseApiClient.mockReturnValue(FAKE_CLIENT);
    mockList.mockReturnValue(new Promise(() => undefined));

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await act(async () => {
      await result.current.verifyAll();
    });

    expect(mockVerify).not.toHaveBeenCalled();
  });

  it("should not verify anything for a read-only operator", async () => {
    mockUseApiClient.mockReturnValue(READ_ONLY_CLIENT);
    mockList.mockResolvedValue({ items: unverified });

    const { result } = renderHook(() => useCompetitorAccounts(config));
    await waitFor(() => expect(result.current.items).not.toBeNull());
    await act(async () => {
      await result.current.verifyAll();
    });

    expect(mockVerify).not.toHaveBeenCalled();
  });
});

it("routes same-account verify retry and deletion by the selected authority key", async () => {
  mockUseApiClient.mockReturnValue(FAKE_CLIENT);
  const accounts = ["alpha", "beta"].map((authorityId) => ({
    awsAccountId: "000000000000",
    simulatorAuthority: { authorityId, generation: 1 },
    verified: false,
  }));
  mockList.mockResolvedValue({ items: accounts });
  mockVerify
    .mockRejectedValueOnce(new Error("alpha unavailable"))
    .mockResolvedValue({ ...accounts[0], verified: true });
  const { result } = renderHook(() => useCompetitorAccounts(config));
  await waitFor(() => expect(result.current.items).toHaveLength(2));
  await act(() => result.current.verify("sim:alpha:1:000000000000"));
  expect(result.current.error).not.toBeNull();
  expect(result.current.lastVerified).toBeNull();
  await act(() => result.current.verify("sim:alpha:1:000000000000"));
  expect(result.current.lastVerified?.simulatorAuthority?.authorityId).toBe("alpha");
  expect(mockVerify).toHaveBeenLastCalledWith(FAKE_CLIENT, "000000000000", {
    authorityId: "alpha",
    generation: 1,
  });
  await act(() => result.current.remove("sim:beta:1:000000000000"));
  expect(mockDelete).toHaveBeenLastCalledWith(FAKE_CLIENT, "000000000000", {
    authorityId: "beta",
    generation: 1,
  });
});
