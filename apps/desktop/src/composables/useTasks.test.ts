import { describe, expect, it, vi, beforeEach } from "vitest";

type EventCb<T> = (e: { payload: T }) => void;

const invokeMock = vi.hoisted(() => vi.fn());
const listeners = vi.hoisted(() => new Map<string, EventCb<unknown>>());
const listenMock = vi.hoisted(() =>
  vi.fn(async (name: string, cb: EventCb<unknown>) => {
    listeners.set(name, cb);
    return () => listeners.delete(name);
  }),
);

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@tauri-apps/api/event", () => ({ listen: listenMock }));

import { useTasks } from "./useTasks";
import type { TaskInfo } from "../types";

function task(partial: Partial<TaskInfo>): TaskInfo {
  return {
    id: 1,
    url: "https://example.com/file",
    filename: "file",
    output: "out/file",
    status: "downloading",
    downloaded: 0,
    total: 100,
    speedBps: 0,
    threads: 4,
    supportsRange: true,
    resumed: false,
    speedLimitBps: null,
    checksumAlgo: null,
    error: null,
    createdAt: 0,
    updatedAt: 0,
    finishedAt: null,
    chunks: [],
    segmentMode: false,
    ...partial,
  };
}

/** Subscribe handlers and make `listeners.emit` available to tests. */
const emit = (name: string, payload: unknown) =>
  listeners.get(name)?.({ payload } as never);

beforeEach(() => {
  invokeMock.mockReset();
  listeners.clear();
  listenMock.mockClear();
});

describe("useTasks", () => {
  it("init loads the task list via list_tasks and subscribes to events", async () => {
    invokeMock.mockResolvedValueOnce([task({ id: 7 }), task({ id: 3 })]);
    const { init, list } = useTasks();
    await init();

    expect(invokeMock).toHaveBeenCalledWith("list_tasks");
    expect(listenMock).toHaveBeenCalledWith("task-updated", expect.any(Function));
    expect(listenMock).toHaveBeenCalledWith("task-removed", expect.any(Function));
    // sorted newest first
    expect(list.value.map((t) => t.id)).toEqual([7, 3]);
  });

  it("task-updated events patch an existing task in place", async () => {
    invokeMock.mockResolvedValueOnce([task({ id: 7, downloaded: 10 })]);
    const { init, list } = useTasks();
    await init();

    emit("task-updated", task({ id: 7, downloaded: 80, status: "verifying" }));
    expect(list.value[0].downloaded).toBe(80);
    expect(list.value[0].status).toBe("verifying");
  });

  it("task-updated events add tasks the backend spawned later", async () => {
    invokeMock.mockResolvedValueOnce([]);
    const { init, list } = useTasks();
    await init();

    emit("task-updated", task({ id: 99, filename: "late.zip" }));
    expect(list.value.map((t) => t.id)).toEqual([99]);
  });

  it("task-removed events delete the task", async () => {
    invokeMock.mockResolvedValueOnce([task({ id: 7 }), task({ id: 3 })]);
    const { init, list } = useTasks();
    await init();

    emit("task-removed", { id: 7, deletedFiles: false });
    expect(list.value.map((t) => t.id)).toEqual([3]);
  });

  it("rescan replaces the whole store from list_tasks", async () => {
    invokeMock.mockResolvedValueOnce([task({ id: 7 })]);
    const { init, rescan, list } = useTasks();
    await init();

    invokeMock.mockResolvedValueOnce([task({ id: 1 }), task({ id: 2 })]);
    await rescan();
    expect(list.value.map((t) => t.id)).toEqual([2, 1]);
  });

  it("actions forward to the matching IPC commands", async () => {
    invokeMock.mockResolvedValue([]);
    const { init, pause, resume, remove, setGlobalLimit, getGlobalLimit } = useTasks();
    await init();
    invokeMock.mockClear();

    void pause(7);
    expect(invokeMock).toHaveBeenCalledWith("pause_task", { id: 7 });

    void resume(7);
    expect(invokeMock).toHaveBeenCalledWith("resume_task", { id: 7 });

    void remove(7, true);
    expect(invokeMock).toHaveBeenCalledWith("remove_task", { id: 7, deleteFiles: true });

    void setGlobalLimit(1_000_000);
    expect(invokeMock).toHaveBeenCalledWith("set_global_limit", { bytesPerSec: 1_000_000 });

    invokeMock.mockResolvedValueOnce(2_000_000);
    void getGlobalLimit();
    expect(invokeMock).toHaveBeenCalledWith("global_limit");
  });

  it("completed-task file actions forward to the matching IPC commands", async () => {
    invokeMock.mockResolvedValue([]);
    const { init, openFile, showInFolder, moveTaskFile, taskFileExists, redownload } = useTasks();
    await init();
    invokeMock.mockClear();

    void openFile("C:/d/a.zip");
    expect(invokeMock).toHaveBeenCalledWith("open_file", { path: "C:/d/a.zip" });

    void showInFolder("C:/d/a.zip");
    expect(invokeMock).toHaveBeenCalledWith("show_in_folder", { path: "C:/d/a.zip" });

    void moveTaskFile(3, "C:/new");
    expect(invokeMock).toHaveBeenCalledWith("move_task_file", { id: 3, destDir: "C:/new" });

    void taskFileExists(3);
    expect(invokeMock).toHaveBeenCalledWith("task_file_exists", { id: 3 });

    void redownload(3);
    expect(invokeMock).toHaveBeenCalledWith("redownload_task", { id: 3 });
  });
});
