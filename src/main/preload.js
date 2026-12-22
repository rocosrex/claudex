'use strict';

const { contextBridge, ipcRenderer, webUtils } = require('electron');

contextBridge.exposeInMainWorld('api', {
  // Projects
  projects: {
    list: () => ipcRenderer.invoke('projects:list'),
    create: (data) => ipcRenderer.invoke('projects:create', data),
    update: (id, data) => ipcRenderer.invoke('projects:update', id, data),
    delete: (id) => ipcRenderer.invoke('projects:delete', id),
    selectFolder: () => ipcRenderer.invoke('projects:selectFolder'),
  },
  // Todos
  todos: {
    list: (projectId) => ipcRenderer.invoke('todos:list', projectId),
    create: (projectId, data) => ipcRenderer.invoke('todos:create', projectId, data),
    update: (id, data) => ipcRenderer.invoke('todos:update', id, data),
    delete: (id) => ipcRenderer.invoke('todos:delete', id),
  },
  // Notes
  notes: {
    list: (projectId) => ipcRenderer.invoke('notes:list', projectId),
    create: (projectId, data) => ipcRenderer.invoke('notes:create', projectId, data),
    update: (id, data) => ipcRenderer.invoke('notes:update', id, data),
    delete: (id) => ipcRenderer.invoke('notes:delete', id),
  },
  // Time Logs
  timelogs: {
    list: (projectId) => ipcRenderer.invoke('timelogs:list', projectId),
    start: (projectId, desc) => ipcRenderer.invoke('timelogs:start', projectId, desc),
    stop: (id) => ipcRenderer.invoke('timelogs:stop', id),
  },
  // Activity
  activity: {
    list: (projectId, limit) => ipcRenderer.invoke('activity:list', projectId, limit),
  },
  // Attachments
  attachments: {
    list: (todoId) => ipcRenderer.invoke('attachments:list', todoId),
    add: (todoId, filePath, fileName) => ipcRenderer.invoke('attachments:add', todoId, filePath, fileName),
    remove: (id) => ipcRenderer.invoke('attachments:remove', id),
    selectFile: () => ipcRenderer.invoke('attachments:selectFile'),
    readFile: (filePath) => ipcRenderer.invoke('attachments:readFile', filePath),
    openInFinder: (filePath) => ipcRenderer.invoke('attachments:openInFinder', filePath),
  },
  // Terminal
  terminal: {
    create: (projectId, path) => ipcRenderer.invoke('terminal:create', projectId, path),
    createSSH: (projectId, sshConfig) => ipcRenderer.invoke('terminal:createSSH', projectId, sshConfig),
    input: (termId, data) => ipcRenderer.send('terminal:input', termId, data),
    resize: (termId, cols, rows) => ipcRenderer.send('terminal:resize', termId, cols, rows),
    close: (termId) => ipcRenderer.invoke('terminal:close', termId),
    runClaude: (termId) => ipcRenderer.invoke('terminal:runClaude', termId),
    onData: (callback) => ipcRenderer.on('terminal:data', (_, termId, data) => callback(termId, data)),
    onExit: (callback) => ipcRenderer.on('terminal:exit', (_, termId) => callback(termId)),
    openExternal: (path, runClaude) => ipcRenderer.invoke('terminal:openExternal', path, runClaude),
  },
  // Clipboard — written by the main process, so it works while the document is unfocused
  clipboard: {
    writeText: (text) => ipcRenderer.send('clipboard:writeText', text),
  },
  // Window
  window: {
    setCompact: (compact, width) => ipcRenderer.invoke('window:setCompact', compact, width),
    setAlwaysOnTop: (onTop) => ipcRenderer.invoke('window:setAlwaysOnTop', onTop),
  },
  // Security
  security: {
    encryptPassword: (plaintext) => ipcRenderer.invoke('security:encryptPassword', plaintext),
    decryptPassword: (base64) => ipcRenderer.invoke('security:decryptPassword', base64),
    selectKeyFile: () => ipcRenderer.invoke('security:selectKeyFile'),
  },
  // Shell
  shell: {
    revealInFinder: (folderPath) => ipcRenderer.invoke('shell:revealInFinder', folderPath),
    openExternal: (url) => ipcRenderer.invoke('shell:openExternal', url),
  },
  // Files
  files: {
    listDir: (dirPath) => ipcRenderer.invoke('files:listDir', dirPath),
    read: (filePath) => ipcRenderer.invoke('files:read', filePath),
    readBinary: (filePath) => ipcRenderer.invoke('files:readBinary', filePath),
    write: (filePath, content) => ipcRenderer.invoke('files:write', filePath, content),
    create: (dirPath, fileName) => ipcRenderer.invoke('files:create', dirPath, fileName),
    createDir: (parentPath, dirName) => ipcRenderer.invoke('files:createDir', parentPath, dirName),
    delete: (targetPath) => ipcRenderer.invoke('files:delete', targetPath),
    copyTo: (src, dest) => ipcRenderer.invoke('files:copyTo', src, dest),
    move: (src, dest) => ipcRenderer.invoke('files:move', src, dest),
    getFilePath: (file) => webUtils.getPathForFile(file),
  },
  // File Watcher
  watcher: {
    start: (projectId, projectPath) => ipcRenderer.invoke('watcher:start', projectId, projectPath),
    stop: (projectId) => ipcRenderer.invoke('watcher:stop', projectId),
    onChange: (callback) => ipcRenderer.on('watcher:change', (_, projectId, data) => callback(projectId, data)),
  },
  // Remote Files (SFTP)
  remote: {
    listFiles: (projectId, remotePath) => ipcRenderer.invoke('remote:listFiles', projectId, remotePath),
    readFile: (projectId, remotePath) => ipcRenderer.invoke('remote:readFile', projectId, remotePath),
    readBinary: (projectId, remotePath) => ipcRenderer.invoke('remote:readBinary', projectId, remotePath),
    writeFile: (projectId, remotePath, content) => ipcRenderer.invoke('remote:writeFile', projectId, remotePath, content),
    moveFile: (projectId, src, dest) => ipcRenderer.invoke('remote:moveFile', projectId, src, dest),
    uploadBinary: (projectId, remotePath, base64) => ipcRenderer.invoke('remote:uploadBinary', projectId, remotePath, base64),
    homeDir: (projectId) => ipcRenderer.invoke('remote:homeDir', projectId),
    disconnect: (projectId) => ipcRenderer.invoke('remote:disconnect', projectId),
    testConnection: (sshConfig) => ipcRenderer.invoke('remote:testConnection', sshConfig),
    browseDirs: (sshConfig, remotePath) => ipcRenderer.invoke('remote:browseDirs', sshConfig, remotePath),
  },
  // STT (Speech-to-Text)
  stt: {
    transcribe: (wavBuffer, options) => ipcRenderer.invoke('stt:transcribe', wavBuffer, options),
    checkInstalled: () => ipcRenderer.invoke('stt:checkInstalled'),
    installWhisper: () => ipcRenderer.invoke('stt:installWhisper'),
    downloadModel: (modelName) => ipcRenderer.invoke('stt:downloadModel', modelName),
    onInstallProgress: (callback) => ipcRenderer.on('stt:installProgress', (_, data) => callback(data)),
  },
  // Speaker Verification
  speaker: {
    checkModel: () => ipcRenderer.invoke('speaker:checkModel'),
    isEnrolled: () => ipcRenderer.invoke('speaker:isEnrolled'),
    enroll: (wavBuffer) => ipcRenderer.invoke('speaker:enroll', wavBuffer),
    verify: (wavBuffer, threshold) => ipcRenderer.invoke('speaker:verify', wavBuffer, threshold),
    deleteEnrollment: () => ipcRenderer.invoke('speaker:deleteEnrollment'),
  },
  // Stats
  stats: {
    dashboard: () => ipcRenderer.invoke('stats:dashboard'),
  },
  // Updater
  updater: {
    check: () => ipcRenderer.invoke('updater:check'),
    install: () => ipcRenderer.invoke('updater:install'),
    onStatus: (callback) => ipcRenderer.on('updater:status', (_, data) => callback(data)),
  },
  // Diagnostics (renderer heartbeat for crash logging)
  diag: {
    heartbeat: (payload) => ipcRenderer.send('diag:heartbeat', payload),
  },
});
