// 小工具组件包：Tauri 命令封装。
// 后端命令名保持 plugin_* 以兼容现有插件 ABI 与持久化数据，组件内部统一称“小工具”。
import { invoke } from '@tauri-apps/api/core';

export function getToolDir() {
  return invoke('get_plugin_dir');
}

export function listTools() {
  return invoke('list_plugins');
}

export function invokeTool(key, action, args) {
  return invoke('invoke_plugin', { key, action, args });
}

export function setToolEnabled(key, enabled) {
  return invoke('set_plugin_enabled', { key, enabled });
}

export function removeTool(key) {
  return invoke('remove_plugin', { key });
}

export function installTool() {
  return invoke('install_plugin');
}

export function openToolsDir() {
  return invoke('open_plugins_dir');
}

export function pickTextFile(title) {
  return invoke('pick_text_file', { title });
}

export function pickExportDir(title) {
  return invoke('pick_export_dir', { title });
}

export function pickExportFile(defaultFileName, defaultDir) {
  return invoke('pick_export_file', { defaultFileName, defaultDir });
}
