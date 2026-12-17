import { invoke as tauriInvoke, type InvokeArgs, type InvokeOptions } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { host, type AppWindow } from './host'

/** Calls a command of the reader's backend (the plugin in `src-tauri/plugin`). */
export const invoke = <T>(command: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> =>
  tauriInvoke<T>(`plugin:books|${command}`, args, options)

/** The window the page is in, which may be another app's. */
export const currentWindow = (): AppWindow => host?.window ?? getCurrentWindow()
