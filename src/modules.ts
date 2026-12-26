/** The modules' ids as the backend names them (`modules::id` in src-tauri/src/modules.rs). */
export const MODULE = {
  epub: 'format:epub',
  fb2: 'format:fb2',
  pdf: 'format:pdf',
  catalogs: 'capability:catalogs',
  progressSync: 'capability:progress-sync',
  organize: 'capability:organize',
  tools: 'capability:tools',
  fileTypes: 'capability:file-types',
  updateCheck: 'capability:update-check',
  dropbox: 'capability:dropbox',
  oneDrive: 'capability:onedrive',
  googleDrive: 'capability:googledrive',
  webdav: 'capability:webdav',
  folder: 'capability:folder',
} as const
