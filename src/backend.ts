import { invoke as tauriInvoke, type InvokeArgs, type InvokeOptions } from '@tauri-apps/api/core'

/** Calls a command of the reader's backend (the plugin in `src-tauri/plugin`). */
export const invoke = <T>(command: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> =>
  tauriInvoke<T>(`plugin:books|${command}`, args, options)
