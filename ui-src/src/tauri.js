const tauri = window.__TAURI__;

export function isTauri() {
  return !!(tauri && tauri.core && tauri.core.invoke);
}

export async function invoke(cmd, args = {}) {
  if (!isTauri()) throw new Error('Tauri 桥接未就绪');
  return tauri.core.invoke(cmd, args);
}

export async function onAppEvent(handler) {
  if (!tauri || !tauri.event) return () => {};
  const unlisten = await tauri.event.listen('app-event', (e) => handler(e.payload));
  return unlisten;
}
