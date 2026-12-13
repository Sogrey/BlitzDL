import { computed, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { TaskInfo } from "../types";

/** Global task store + IPC actions, driven by backend events. */
export function useTasks() {
  const tasks = ref(new Map<number, TaskInfo>());

  const list = computed(() =>
    Array.from(tasks.value.values()).sort((a, b) => b.id - a.id),
  );

  async function init(): Promise<void> {
    const initial = await invoke<TaskInfo[]>("list_tasks");
    tasks.value = new Map(initial.map((t) => [t.id, t]));
    await listen<TaskInfo>("task-updated", (e) => {
      tasks.value.set(e.payload.id, e.payload);
    });
    await listen<{ id: number; deletedFiles: boolean }>("task-removed", (e) => {
      tasks.value.delete(e.payload.id);
    });
  }

  const pause = (id: number) => invoke("pause_task", { id });
  const resume = (id: number) => invoke("resume_task", { id });
  const remove = (id: number, deleteFiles: boolean) =>
    invoke("remove_task", { id, deleteFiles });
  const redownload = (id: number) => invoke("redownload_task", { id });
  const setGlobalLimit = (bytesPerSec: number | null) =>
    invoke("set_global_limit", { bytesPerSec });

  const getGlobalLimit = () => invoke<number | null>("global_limit");

  // Completed-task file actions ("open" / "show in folder" / "save as").
  const openFile = (path: string) => invoke("open_file", { path });
  const showInFolder = (path: string) => invoke("show_in_folder", { path });
  const moveTaskFile = (id: number, destDir: string) =>
    invoke<string>("move_task_file", { id, destDir });
  const taskFileExists = (id: number) =>
    invoke<boolean | null>("task_file_exists", { id });

  const rescan = async () => {
    const all = await invoke<TaskInfo[]>("list_tasks");
    tasks.value = new Map(all.map((t) => [t.id, t]));
  };

  return {
    tasks,
    list,
    init,
    rescan,
    pause,
    resume,
    remove,
    redownload,
    setGlobalLimit,
    getGlobalLimit,
    openFile,
    showInFolder,
    moveTaskFile,
    taskFileExists,
  };
}
