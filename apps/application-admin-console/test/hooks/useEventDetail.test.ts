import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../../src/api/client";
import { useEventDetail } from "../../src/hooks/useEventDetail";

/**
 * Event 詳細取得 hook。 getEvent を mock し、 guard (= client/eventId 未確定で no-op)、
 * mount-time refresh の success・error(Error / 非 Error)、 manualRefresh の inFlight 制御 +
 * 多重実行 debounce を renderHook で pin する。
 */
const { mockGetEvent } = vi.hoisted(() => ({ mockGetEvent: vi.fn() }));
vi.mock("../../src/api/events-client", () => ({ getEvent: mockGetEvent }));

const CLIENT = {} as ApiClient;
const DETAIL = { eventId: "e1", name: "Spring Cup" };

afterEach(() => vi.clearAllMocks());

describe("useEventDetail", () => {
  it("should fetch the detail (with score events) on mount when client + eventId are valid", async () => {
    mockGetEvent.mockResolvedValue(DETAIL);
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    await waitFor(() => expect(result.current.detail).not.toBeNull());
    expect(result.current.detail).toEqual(DETAIL);
    expect(result.current.error).toBeNull();
    expect(mockGetEvent).toHaveBeenCalledWith(CLIENT, "e1", { withScoreEvents: true });
  });

  it("should request stored team login keys for a mutating operator", async () => {
    mockGetEvent.mockResolvedValue(DETAIL);
    renderHook(() =>
      useEventDetail({
        apiClient: CLIENT,
        eventId: "e1",
        eventIdValid: true,
        withTeamLoginKeys: true,
      }),
    );
    await waitFor(() => expect(mockGetEvent).toHaveBeenCalled());
    expect(mockGetEvent).toHaveBeenCalledWith(CLIENT, "e1", {
      withScoreEvents: true,
      withTeamLoginKeys: true,
    });
  });

  it("keeps a newer manual response when an older request finishes later", async () => {
    let resolveOld: (value: unknown) => void = vi.fn();
    mockGetEvent.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveOld = resolve;
      }),
    );
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    const completed = { ...DETAIL, status: "READY" };
    mockGetEvent.mockResolvedValueOnce(completed);
    await act(async () => {
      await result.current.manualRefresh();
    });
    expect(result.current.detail).toEqual(completed);
    await act(async () => {
      resolveOld({ ...DETAIL, status: "DEPLOYING" });
    });
    expect(result.current.detail).toEqual(completed);
  });

  it("should no-op when the client is missing / eventId invalid / eventId undefined", async () => {
    for (const args of [
      { apiClient: null, eventId: "e1", eventIdValid: true },
      { apiClient: CLIENT, eventId: "e1", eventIdValid: false },
      { apiClient: CLIENT, eventId: undefined, eventIdValid: true },
    ] as const) {
      const { result } = renderHook(() => useEventDetail(args));
      // 同期的に guard を抜けるので microtask 後も detail は null。
      await act(async () => {});
      expect(result.current.detail).toBeNull();
    }
    expect(mockGetEvent).not.toHaveBeenCalled();
  });

  it("should set error.message on a fetch failure (Error) and stringify non-Error throwables", async () => {
    mockGetEvent.mockRejectedValueOnce(new Error("boom"));
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    await waitFor(() => expect(result.current.error).toBe("boom"));

    mockGetEvent.mockRejectedValueOnce("plain-string-error");
    await act(async () => {
      await result.current.refresh();
    });
    expect(result.current.error).toBe("plain-string-error");
  });

  it("should toggle manualRefreshInFlight around a manual refresh", async () => {
    mockGetEvent.mockResolvedValue(DETAIL);
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    await waitFor(() => expect(result.current.detail).not.toBeNull());

    await act(async () => {
      await result.current.manualRefresh();
    });
    expect(result.current.manualRefreshInFlight).toBe(false);
  });

  it("should debounce a second manual refresh while one is in flight", async () => {
    let resolveGet: (v: unknown) => void = () => {};
    mockGetEvent.mockReturnValue(
      new Promise((resolve) => {
        resolveGet = resolve;
      }),
    );
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );

    // 1st manual refresh — getEvent は pending のままなので inFlight=true で留まる。
    act(() => {
      void result.current.manualRefresh();
    });
    await waitFor(() => expect(result.current.manualRefreshInFlight).toBe(true));
    const callsWhileInFlight = mockGetEvent.mock.calls.length;

    // 2nd manual refresh while in-flight → guard で即 return (= getEvent を呼ばない)。
    await act(async () => {
      await result.current.manualRefresh();
    });
    expect(mockGetEvent.mock.calls).toHaveLength(callsWhileInFlight);

    // 1st を解決して後始末。
    await act(async () => {
      resolveGet(DETAIL);
    });
    await waitFor(() => expect(result.current.manualRefreshInFlight).toBe(false));
  });
});

/**
 * 進行中イベントの自動更新 (Issue 2987)。
 *
 * この画面は「ライブイベント中に開きっぱなしで監視する」のが最も典型的な使い方で、
 * mount 時 1 回だけ取得する実装では、参加者が提出してスコアが動いても運営の画面は
 * 0 pt と「まだスコア変動の履歴がありません」のまま止まる。実測でそうなった。
 *
 * ここで固定するのは「動いている間だけポーリングする」こと。終了済み・開始前の
 * イベントまで叩き続けると、開きっぱなしのタブが無駄に API を打ち続ける。
 */
describe("useEventDetail auto-refresh (Issue 2987)", () => {
  const POLL_MS = 30_000;
  const RUNNING = {
    eventId: "e1",
    name: "Live Cup",
    startsAt: "2026-05-20T09:00:00.000Z",
    endsAt: "2026-05-20T18:00:00.000Z",
  };

  /** 進行中の時刻へ固定してから hook を立ち上げ、最初の取得を待つ。 */
  async function mount(detail: unknown, now: string) {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(now));
    mockGetEvent.mockResolvedValue(detail);
    const rendered = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    return rendered;
  }

  afterEach(() => vi.useRealTimers());

  it("should keep refreshing while the event is running", async () => {
    const { result } = await mount(RUNNING, "2026-05-20T12:00:00.000Z");
    expect(result.current.detail).toEqual(RUNNING);
    const afterMount = mockGetEvent.mock.calls.length;

    await act(async () => {
      await vi.advanceTimersByTimeAsync(POLL_MS * 2);
    });
    // 2 tick 分だけ増えていること。mount 時の 1 回と区別して数える。
    expect(mockGetEvent.mock.calls).toHaveLength(afterMount + 2);
  });

  it("should not poll once the event has ended", async () => {
    const { result } = await mount(RUNNING, "2026-05-20T19:00:00.000Z");
    expect(result.current.detail).toEqual(RUNNING);
    const afterMount = mockGetEvent.mock.calls.length;

    await act(async () => {
      await vi.advanceTimersByTimeAsync(POLL_MS * 3);
    });
    expect(mockGetEvent.mock.calls).toHaveLength(afterMount);
  });

  it("should not poll before the event starts", async () => {
    await mount(RUNNING, "2026-05-20T08:00:00.000Z");
    const afterMount = mockGetEvent.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(POLL_MS * 3);
    });
    expect(mockGetEvent.mock.calls).toHaveLength(afterMount);
  });

  it("should still refresh an event whose bounds are not specified", async () => {
    // #536 で backend は要求された field だけ返す。境界が無いことを「終了済み」と
    // 解釈すると、指定の緩いイベントが黙って固まる。開いている側へ倒す。
    const { result } = await mount({ eventId: "e1", name: "Open Cup" }, "2026-05-20T12:00:00.000Z");
    expect(result.current.detail).not.toBeNull();
    const afterMount = mockGetEvent.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(POLL_MS);
    });
    expect(mockGetEvent.mock.calls).toHaveLength(afterMount + 1);
  });
});

describe("useEventDetail request lifecycle", () => {
  it("invalidates both successful and failed responses when the event becomes unavailable", async () => {
    for (const fails of [false, true]) {
      let settle: () => void = () => {
        /* Assigned when the pending request is created. */
      };
      mockGetEvent.mockReturnValueOnce(
        new Promise((resolve, reject) => {
          settle = () => (fails ? reject(new Error("old event failure")) : resolve(DETAIL));
        }),
      );
      const { result, rerender, unmount } = renderHook(
        ({ valid }) => useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: valid }),
        { initialProps: { valid: true } },
      );
      rerender({ valid: false });
      await act(async () => settle());
      expect(result.current.detail).toBeNull();
      expect(result.current.error).toBeNull();
      unmount();
    }
  });

  it("ignores an older failure after a newer manual refresh succeeds", async () => {
    let rejectOld: (reason: Error) => void = () => {
      /* Assigned when the pending request is created. */
    };
    mockGetEvent.mockReturnValueOnce(
      new Promise((_, reject) => {
        rejectOld = reject;
      }),
    );
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    mockGetEvent.mockResolvedValueOnce(DETAIL);
    await act(async () => {
      await result.current.manualRefresh();
    });
    await act(async () => rejectOld(new Error("stale")));
    expect(result.current.detail).toEqual(DETAIL);
    expect(result.current.error).toBeNull();
  });

  it("debounces simultaneous manual refresh clicks before React rerenders", async () => {
    mockGetEvent.mockResolvedValueOnce(DETAIL);
    const { result } = renderHook(() =>
      useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
    );
    await waitFor(() => expect(result.current.detail).toEqual(DETAIL));
    let resolveManual: (detail: unknown) => void = () => {
      /* Assigned when the pending request is created. */
    };
    mockGetEvent.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveManual = resolve;
      }),
    );
    act(() => {
      void result.current.manualRefresh();
      void result.current.manualRefresh();
    });
    expect(mockGetEvent).toHaveBeenCalledTimes(2);
    await act(async () => resolveManual(DETAIL));
    expect(result.current.manualRefreshInFlight).toBe(false);
  });

  it("lets a slow polling response finish instead of superseding it every tick", async () => {
    vi.useFakeTimers();
    try {
      mockGetEvent.mockResolvedValueOnce(DETAIL);
      const { result } = renderHook(() =>
        useEventDetail({ apiClient: CLIENT, eventId: "e1", eventIdValid: true }),
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      let resolvePoll: (detail: unknown) => void = () => {
        /* Assigned when the pending request is created. */
      };
      mockGetEvent.mockReturnValueOnce(
        new Promise((resolve) => {
          resolvePoll = resolve;
        }),
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(90_000);
      });
      expect(mockGetEvent).toHaveBeenCalledTimes(2);
      const updated = { ...DETAIL, name: "Updated after slow response" };
      await act(async () => resolvePoll(updated));
      expect(result.current.detail).toEqual(updated);
      mockGetEvent.mockResolvedValueOnce(updated);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      expect(mockGetEvent).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });
});
