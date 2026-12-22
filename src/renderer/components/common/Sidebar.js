// Sidebar - Left navigation panel
import { store } from '../../store/store.js';
import { Modal } from '../common/Modal.js';
import { Toast } from '../common/Toast.js';
import { TerminalSettingsModal } from '../terminal/TerminalSettingsModal.js';

const TEXT_EXTENSIONS = new Set([
  '.md', '.txt', '.js', '.jsx', '.ts', '.tsx', '.json', '.css', '.scss',
  '.html', '.xml', '.yaml', '.yml', '.toml', '.ini', '.cfg', '.conf',
  '.sh', '.bash', '.zsh', '.fish', '.py', '.rb', '.rs', '.go', '.java',
  '.kt', '.swift', '.c', '.cpp', '.h', '.hpp', '.cs', '.lua', '.sql',
  '.graphql', '.prisma', '.env', '.gitignore', '.dockerfile', '.makefile',
  '.cmake', '.gradle', '.properties', '.svg', '.lock', '.log',
]);

function isTextFile(name) {
  const lower = name.toLowerCase();
  const dotIdx = lower.lastIndexOf('.');
  if (dotIdx === -1) return false;
  return TEXT_EXTENSIONS.has(lower.slice(dotIdx));
}

function isPdfFile(name) {
  return name.toLowerCase().endsWith('.pdf');
}

function getFileIcon(name) {
  const lower = name.toLowerCase();
  const ext = lower.slice(lower.lastIndexOf('.'));
  const map = {
    '.js': '📜', '.jsx': '📜', '.ts': '📘', '.tsx': '📘',
    '.json': '📋', '.css': '🎨', '.scss': '🎨', '.html': '🌐', '.xml': '🌐',
    '.md': '📄', '.txt': '🗒️',
    '.py': '🐍', '.rb': '💎', '.rs': '🦀', '.go': '🔵',
    '.java': '☕', '.kt': '🟣', '.swift': '🧡', '.c': '⚙️', '.cpp': '⚙️',
    '.h': '⚙️', '.hpp': '⚙️', '.cs': '🟢',
    '.sh': '🔧', '.bash': '🔧', '.zsh': '🔧',
    '.yaml': '⚙️', '.yml': '⚙️', '.toml': '⚙️', '.ini': '⚙️',
    '.pdf': '📕',
    '.sql': '🗃️', '.graphql': '🔗', '.prisma': '🔗',
    '.svg': '🖼️', '.gitignore': '🚫', '.env': '🔒',
    '.lock': '🔒', '.log': '📃',
  };
  return map[ext] || '📄';
}

export class Sidebar {
  constructor() {
    this.container = null;
    this.onNavigate = null; // set by App
    this.onToggleMainPane = null; // set by App
    this.onShowMainPane = null; // set by App
    this.onToggleAlwaysOnTop = null; // set by App
    this.expandedProjects = new Set();
    this.expandedFolders = new Set();
    // Per-directory listings: Map<cacheKey, entries[]>
    // For local projects, key is the absolute path. For remote/SSH projects,
    // key is `__remote__:${projectId}` since path is empty.
    this.dirCache = new Map();
    this.draggedProjectId = null;
    this.draggedTreeItem = null; // { absolutePath, name, projectId, remote }
    this.selectedTreeItem = null; // { element, absolutePath, name, projectId, remote, isDirectory }
  }

  render() {
    const el = document.createElement('aside');
    el.className = 'sidebar';
    el.innerHTML = `
      <div class="titlebar-drag pt-10 px-4 pb-2">
        <button class="sidebar-title-btn btn-toggle-main-pane titlebar-no-drag">
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M6 2.5v11"/></svg>
        </button>
        <button class="sidebar-title-btn btn-always-on-top titlebar-no-drag">
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path class="pin-body" d="M5.5 2h5M6.25 2v4.5L4 9.5h8L9.75 6.5V2"/><path d="M8 9.5V14"/></svg>
        </button>
        <div class="flex items-center gap-2 titlebar-no-drag">
          <img src="../assets/claudex.svg" alt="Claudex" class="w-8 h-8 rounded-lg" style="object-fit:contain;">
          <h1 class="text-lg font-semibold text-slate-100">Claudex</h1>
        </div>
      </div>

      <div class="px-3 py-2">
        <input type="text" class="sidebar-search input text-sm" placeholder="Search..." />
      </div>

      <nav class="px-3 py-1 flex flex-col gap-0.5">
        <div class="sidebar-nav-item active" data-view="dashboard">
          <span>📊</span><span>Dashboard</span>
        </div>
        <div class="sidebar-nav-item" data-view="kanban">
          <span>📋</span><span>Kanban Board</span>
        </div>
        <div class="sidebar-nav-item" data-view="terminal">
          <span>⌘</span><span>Workbench</span>
        </div>
        <div class="sidebar-nav-item" data-view="stt">
          <span>🎙️</span><span>STT (Voice)</span>
        </div>
      </nav>

      <div class="px-3 py-2 mt-2 flex-1 overflow-hidden flex flex-col" style="min-height:0;">
        <div class="flex items-center justify-between mb-2 flex-shrink-0">
          <span class="text-xs font-medium text-slate-500 uppercase tracking-wide">Projects</span>
          <span class="sidebar-project-count text-xs text-slate-500"></span>
        </div>
        <div class="sidebar-projects flex flex-col gap-0.5 overflow-y-auto flex-1" style="min-height:0;"></div>
      </div>

      <div class="flex-shrink-0 px-3 py-3 border-t border-slate-700 flex flex-col gap-2">
        <button class="btn-new-project w-full flex items-center justify-center gap-2 py-2 rounded-lg bg-indigo-600/10 text-indigo-400 hover:bg-indigo-600/20 transition-all text-sm font-medium">
          <span>+</span><span>New Project</span>
        </button>
        <button class="btn-toggle-bottom-panel w-full flex items-center justify-center gap-2 py-2 rounded-lg bg-slate-700/50 text-slate-400 hover:bg-slate-700 hover:text-slate-200 transition-all text-sm font-medium"
                title="Bottom Terminal (⌘+\`)">
          <span>⌨️</span><span>Bottom Terminal</span>
        </button>
        <button class="btn-terminal-settings w-full flex items-center justify-center gap-2 py-2 rounded-lg bg-slate-700/50 text-slate-400 hover:bg-slate-700 hover:text-slate-200 transition-all text-sm font-medium"
                title="Terminal Settings">
          <span>⚙️</span><span>Settings</span>
        </button>
        <button class="btn-open-source-licenses w-full flex items-center justify-center gap-2 py-1.5 rounded-lg text-slate-500 hover:text-slate-400 transition-all text-xs"
                title="Open Source Licenses">
          <span>📄</span><span>Open Source Licenses</span>
        </button>
      </div>
    `;

    this.container = el;
    this.setupEvents();
    this.listenToStore();
    this.loadProjects();

    return el;
  }

  // Reflect whether the main pane on the right is collapsed
  setMainPaneCollapsed(collapsed) {
    const btn = this.container.querySelector('.btn-toggle-main-pane');
    const label = collapsed ? 'Show Main Pane' : 'Hide Main Pane';
    btn.title = `${label} (⌘B)`;
    btn.setAttribute('aria-label', label);
    btn.setAttribute('aria-expanded', String(!collapsed));
  }

  setAlwaysOnTop(onTop) {
    const btn = this.container.querySelector('.btn-always-on-top');
    btn.classList.toggle('active', onTop);
    btn.title = `Always on Top: ${onTop ? 'On' : 'Off'}`;
    btn.setAttribute('aria-label', 'Always on Top');
    btn.setAttribute('aria-pressed', String(onTop));
  }

  setupEvents() {
    this.setAlwaysOnTop(false);
    this.container.querySelector('.btn-always-on-top').addEventListener('click', () => {
      this.onToggleAlwaysOnTop?.();
    });
    this.setMainPaneCollapsed(false);
    this.container.querySelector('.btn-toggle-main-pane').addEventListener('click', () => {
      this.onToggleMainPane?.();
    });

    // Navigation items
    this.container.querySelectorAll('.sidebar-nav-item').forEach(item => {
      item.addEventListener('click', () => {
        const view = item.dataset.view;
        if (this.onNavigate) this.onNavigate(view);
        this.setActiveNav(view);
      });
    });

    // New project button
    this.container.querySelector('.btn-new-project').addEventListener('click', () => {
      store.emit('open-project-form', { mode: 'create' });
    });

    // Bottom terminal panel toggle
    this.container.querySelector('.btn-toggle-bottom-panel').addEventListener('click', () => {
      store.emit('toggle-bottom-panel');
    });

    // Terminal settings
    this.container.querySelector('.btn-terminal-settings').addEventListener('click', () => {
      this.onShowMainPane?.();
      const modal = new TerminalSettingsModal();
      modal.open();
    });

    // Open source licenses
    this.container.querySelector('.btn-open-source-licenses').addEventListener('click', () => {
      this.onShowMainPane?.();
      this._openLicensesModal();
    });

    // Search
    this.container.querySelector('.sidebar-search').addEventListener('input', (e) => {
      store.setState({ searchQuery: e.target.value });
    });

    // Close context menu on click outside and deselect tree items
    document.addEventListener('click', (e) => {
      this.closeContextMenu();
      // Deselect tree item if clicking outside the tree
      if (this.selectedTreeItem && !e.target.closest('.sidebar-docs-tree') && !e.target.closest('.sidebar-project-item')) {
        this._deselectTreeItem();
      }
    });

    // Enter key to rename selected tree item
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && this.selectedTreeItem
          && !e.target.closest('.rename-input')
          && !e.target.closest('input')
          && !e.target.closest('textarea')
          && !e.target.closest('[contenteditable]')) {
        e.preventDefault();
        this._startInlineRename(this.selectedTreeItem);
      }
    });

    // File watcher: auto-refresh tree on file system changes
    window.api.watcher.onChange((projectId, data) => {
      if (!this.expandedProjects.has(projectId)) return;
      const { projects } = store.getState();
      const project = projects.find(p => p.id === projectId);
      if (!project) return;

      // chokidar emits absolute paths in data.path; refresh the parent dir.
      const changedPath = data?.path;
      if (!changedPath) return;
      const lastSlash = changedPath.lastIndexOf('/');
      const parentDir = lastSlash > 0 ? changedPath.slice(0, lastSlash) : project.path;
      this.refreshFolder(parentDir, projectId);
    });
  }

  async refreshFolder(dirAbsPath, projectId) {
    // Only refresh directories we've already loaded — no point fetching
    // a folder the user has never expanded.
    if (!this.dirCache.has(dirAbsPath)) return;

    const { projects } = store.getState();
    const project = projects.find(p => p.id === projectId);
    if (!project) return;
    const isRemote = !!project.ssh_host;

    try {
      const entries = isRemote
        ? await window.api.remote.listFiles(projectId, dirAbsPath)
        : await window.api.files.listDir(dirAbsPath);
      if (entries && !entries.error) {
        this.dirCache.set(dirAbsPath, Array.isArray(entries) ? entries : []);
      } else {
        // remote returned {error: ...} — don't poison the cache, just bail.
        return;
      }
    } catch (e) {
      console.error('Failed to refresh folder:', e);
      return;
    }

    // Project-root refresh: full sidebar re-render (existing pattern).
    const rootKey = isRemote ? `__remote__:${projectId}` : project.path;
    if (rootKey === dirAbsPath) {
      this.renderProjects();
      return;
    }

    // Nested folder: try to replace just this subtree in place.
    const tree = this.container.querySelector('.sidebar-docs-tree');
    if (!tree) return this.renderProjects();
    const folderEl = tree.querySelector(`[data-abs="${CSS.escape(dirAbsPath)}"]`);
    const childrenContainer = folderEl?.nextElementSibling;
    if (!folderEl || !childrenContainer?.classList.contains('sidebar-folder-children')) {
      // Can't find the DOM node — fall back to full re-render.
      return this.renderProjects();
    }
    const entries = this.dirCache.get(dirAbsPath) || [];
    // Drop selection if it pointed into the subtree we're about to replace.
    this._deselectTreeItem();
    childrenContainer.innerHTML = '';
    if (entries.length > 0) {
      const folderDepth = Number(folderEl.dataset.depth || '0');
      const childTree = this.renderFileTree(entries, projectId, project.path, folderDepth + 1, isRemote);
      childrenContainer.appendChild(childTree);
    } else {
      childrenContainer.innerHTML = '<div class="text-xs text-slate-500" style="padding-left:2rem;">(empty)</div>';
    }
  }

  _evictCachedDescendants(absPath) {
    // Drop the path itself and any cached children below it.
    this.dirCache.delete(absPath);
    const prefix = absPath.endsWith('/') ? absPath : absPath + '/';
    for (const key of this.dirCache.keys()) {
      if (key.startsWith(prefix)) this.dirCache.delete(key);
    }
  }

  showContextMenu(e, folderPath, project, fileInfo = null) {
    e.preventDefault();
    this.closeContextMenu();

    const menu = document.createElement('div');
    menu.className = 'sidebar-context-menu';
    menu.style.left = `${e.clientX}px`;
    menu.style.top = `${e.clientY}px`;

    const addItem = (icon, label, onClick, color = null) => {
      const item = document.createElement('div');
      item.className = 'sidebar-context-menu-item';
      if (color) item.style.color = color;
      item.textContent = `${icon} ${label}`;
      item.addEventListener('click', (ev) => {
        ev.stopPropagation();
        this.closeContextMenu();
        onClick();
      });
      menu.appendChild(item);
    };

    const addSeparator = () => {
      const sep = document.createElement('div');
      sep.className = 'sidebar-context-menu-separator';
      menu.appendChild(sep);
    };

    // File-specific context menu
    if (fileInfo && !fileInfo.isDirectory) {
      addItem('✏️', 'Rename', () => {
        this._startInlineRename(fileInfo);
      });
      addSeparator();
      if (folderPath) {
        addItem('📂', 'Reveal in Finder', () => {
          window.api.shell.revealInFinder(folderPath);
        });
        addSeparator();
      }
      addItem('🗑', 'Delete', () => {
        this._confirmDeleteFile(fileInfo);
      }, '#f87171');
    }
    // Folder context menu (from tree)
    else if (fileInfo && fileInfo.isDirectory) {
      addItem('📝', 'New Markdown File', () => {
        this._createNewFile(fileInfo.absolutePath, fileInfo.projectId, '.md');
      });
      addItem('📄', 'New File', () => {
        this._createNewFile(fileInfo.absolutePath, fileInfo.projectId);
      });
      addItem('📁', 'New Folder', () => {
        this._createNewFolder(fileInfo.absolutePath, fileInfo.projectId);
      });
      addSeparator();
      addItem('✏️', 'Rename', () => {
        this._startInlineRename(fileInfo);
      });
      addSeparator();
      if (folderPath) {
        addItem('📂', 'Reveal in Finder', () => {
          window.api.shell.revealInFinder(folderPath);
        });
      }
      if (project) {
        addItem('🔄', 'Refresh', () => {
          this.refreshFolder(fileInfo.absolutePath, fileInfo.projectId);
        });
      }
      addSeparator();
      addItem('🗑', 'Delete', () => {
        this._confirmDeleteFile(fileInfo);
      }, '#f87171');
    }
    // Project-level context menu
    else if (project) {
      const projectPath = project.path;
      addItem('⌘', 'Add to Workbench', () => {
        this._addProjectToWorkbench(project);
      });
      addSeparator();
      if (projectPath && !project.ssh_host) {
        addItem('🖥', 'Open New Terminal', () => {
          window.api.terminal.openExternal(projectPath, false)
            .then(() => Toast.show(`Opened Terminal in ${project.name}`, 'info'))
            .catch((err) => Toast.show(`Failed to open Terminal: ${err.message || err}`, 'error'));
        });
        addSeparator();
        addItem('📝', 'New Markdown File', () => {
          this._createNewFile(projectPath, project.id, '.md');
        });
        addItem('📄', 'New File', () => {
          this._createNewFile(projectPath, project.id);
        });
        addItem('📁', 'New Folder', () => {
          this._createNewFolder(projectPath, project.id);
        });
        addSeparator();
        addItem('📂', 'Reveal in Finder', () => {
          window.api.shell.revealInFinder(projectPath);
        });
      }
      addItem('🔄', 'Refresh', () => {
        const rootKey = project.ssh_host ? `__remote__:${project.id}` : project.path;
        this.refreshFolder(rootKey, project.id);
      });
      addSeparator();
      addItem('🗑', 'Delete Project', () => {
        this.confirmDeleteProject(project);
      }, '#f87171');
    }

    document.body.appendChild(menu);
    this.activeContextMenu = menu;

    // Adjust position if menu goes off-screen
    requestAnimationFrame(() => {
      const rect = menu.getBoundingClientRect();
      if (rect.right > window.innerWidth) menu.style.left = `${window.innerWidth - rect.width - 8}px`;
      if (rect.bottom > window.innerHeight) menu.style.top = `${window.innerHeight - rect.height - 8}px`;
    });
  }

  async _addProjectToWorkbench(project) {
    const app = window.app;
    if (!app) return;

    if (this.onNavigate) this.onNavigate('terminal');

    const waitForView = () => new Promise((resolve) => {
      const start = Date.now();
      const tick = () => {
        if (app.multiTerminalView && app.multiTerminalView.container) return resolve(true);
        if (Date.now() - start > 3000) return resolve(false);
        requestAnimationFrame(tick);
      };
      tick();
    });

    const ready = await waitForView();
    if (!ready) {
      Toast.show('Workbench failed to open', 'error');
      return;
    }

    const view = app.multiTerminalView;
    try {
      if (project.ssh_host) {
        await view.addSSHTerminal(project.id, `🔒 ${project.ssh_username}@${project.ssh_host}`);
      } else {
        const title = `${project.icon || '📁'} ${project.name}`;
        await view.addTerminal(project.id, project.path || '', title);
      }
    } catch (e) {
      Toast.show(`Failed to add terminal: ${e.message || e}`, 'error');
    }
  }

  _showInputModal(title, label, defaultValue, onSubmit) {
    const content = document.createElement('div');
    content.innerHTML = `
      <label class="block text-sm text-slate-300 mb-2">${label}</label>
      <input type="text" class="modal-input w-full px-3 py-2 rounded-lg bg-slate-800 border border-slate-600 text-slate-100 text-sm focus:outline-none focus:border-indigo-500" value="${defaultValue}" />
    `;
    const input = content.querySelector('input');

    const modal = new Modal({
      title,
      content,
      confirmText: 'Create',
      onConfirm: () => {
        const value = input.value.trim();
        if (value) {
          modal.close();
          onSubmit(value);
        }
      },
    });
    modal.open();

    // Focus and select filename (without extension)
    requestAnimationFrame(() => {
      input.focus();
      const dotIdx = defaultValue.lastIndexOf('.');
      input.setSelectionRange(0, dotIdx > 0 ? dotIdx : defaultValue.length);
    });

    // Enter to confirm
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        const value = input.value.trim();
        if (value) {
          modal.close();
          onSubmit(value);
        }
      }
    });
  }

  _createNewFile(parentPath, projectId, extension = '') {
    const defaultName = extension === '.md' ? 'untitled.md' : 'untitled';
    const label = extension === '.md' ? 'Markdown file name:' : 'File name:';

    this._showInputModal('New File', label, defaultName, async (name) => {
      let fileName = name;
      if (extension === '.md' && !fileName.endsWith('.md')) {
        fileName += '.md';
      }

      try {
        const result = await window.api.files.create(parentPath, fileName);
        if (result && result.error) {
          Toast.show(`Failed to create file: ${result.error}`, 'error');
        } else {
          Toast.show(`Created ${fileName}`, 'success');
          await this.refreshFolder(parentPath, projectId);
          // Open the new file in editor if it's a text file
          if (isTextFile(fileName)) {
            const { projects } = store.getState();
            const project = projects.find(p => p.id === projectId);
            if (this.onNavigate && project) {
              this.onNavigate('docs-editor', {
                projectId,
                filePath: result.filePath,
                projectPath: project.path,
                remote: false,
              });
            }
          }
        }
      } catch (err) {
        Toast.show(`Failed to create file: ${err.message}`, 'error');
      }
    });
  }

  _createNewFolder(parentPath, projectId) {
    this._showInputModal('New Folder', 'Folder name:', 'new-folder', async (name) => {
      try {
        const result = await window.api.files.createDir(parentPath, name);
        if (result && result.error) {
          Toast.show(`Failed to create folder: ${result.error}`, 'error');
        } else {
          Toast.show(`Created folder ${name}`, 'success');
          await this.refreshFolder(parentPath, projectId);
        }
      } catch (err) {
        Toast.show(`Failed to create folder: ${err.message}`, 'error');
      }
    });
  }

  _confirmDeleteFile(fileInfo) {
    const typeLabel = fileInfo.isDirectory ? 'folder' : 'file';
    const modal = new Modal({
      title: `Delete ${typeLabel}`,
      content: `<p class="text-slate-300">Are you sure you want to delete "<strong>${fileInfo.name}</strong>"?</p>${fileInfo.isDirectory ? '<p class="text-sm text-slate-500 mt-2">All contents will be permanently deleted.</p>' : ''}`,
      confirmText: 'Delete',
      onConfirm: async () => {
        try {
          const result = await window.api.files.delete(fileInfo.absolutePath);
          if (result && result.error) {
            Toast.show(`Failed to delete: ${result.error}`, 'error');
          } else {
            Toast.show(`Deleted ${fileInfo.name}`, 'info');
            if (fileInfo.isDirectory) {
              this._evictCachedDescendants(fileInfo.absolutePath);
            }
            const lastSlash = fileInfo.absolutePath.lastIndexOf('/');
            const parentDir = lastSlash > 0 ? fileInfo.absolutePath.slice(0, lastSlash) : fileInfo.absolutePath;
            this.refreshFolder(parentDir, fileInfo.projectId);
          }
          modal.close();
        } catch (err) {
          Toast.show(`Failed to delete: ${err.message}`, 'error');
        }
      },
    });
    modal.open();
    const confirmBtn = modal.overlay.querySelector('.modal-confirm-btn');
    if (confirmBtn) {
      confirmBtn.className = 'text-sm px-4 py-2 rounded-lg bg-red-600 text-white hover:bg-red-700 transition-all';
    }
  }

  _startInlineRename(fileInfo) {
    const el = fileInfo.element;
    if (!el) return;
    this._enterRenameMode(el, fileInfo);
  }

  _enterRenameMode(el, fileInfo) {
    // Prevent double-rename
    if (el.querySelector('.rename-input')) return;

    const nameSpan = fileInfo.isDirectory
      ? el.querySelector('.folder-name')
      : el;

    if (!nameSpan) return;

    const oldName = fileInfo.name;
    const input = document.createElement('input');
    input.type = 'text';
    input.className = 'rename-input';
    input.value = oldName;

    // For files, select name without extension
    const dotIdx = oldName.lastIndexOf('.');
    const selectEnd = (!fileInfo.isDirectory && dotIdx > 0) ? dotIdx : oldName.length;

    if (fileInfo.isDirectory) {
      // Replace just the folder name span content
      nameSpan.textContent = '';
      nameSpan.appendChild(input);
    } else {
      // Replace the entire file item content with icon + input
      const icon = el.querySelector('.docs-file-icon');
      const iconText = icon ? icon.textContent : '📄';
      el.textContent = '';
      const iconSpan = document.createElement('span');
      iconSpan.className = 'docs-file-icon';
      iconSpan.textContent = iconText;
      el.appendChild(iconSpan);
      el.appendChild(document.createTextNode(' '));
      el.appendChild(input);
    }

    input.focus();
    input.setSelectionRange(0, selectEnd);

    const parentDir = fileInfo.absolutePath.substring(0, fileInfo.absolutePath.lastIndexOf('/'));

    const commitRename = async () => {
      const newName = input.value.trim();
      if (!newName || newName === oldName) {
        // Revert
        this.refreshFolder(parentDir, fileInfo.projectId);
        return;
      }

      const newPath = parentDir + '/' + newName;

      try {
        const result = await window.api.files.move(fileInfo.absolutePath, newPath);
        if (result && result.error) {
          Toast.show(`Rename failed: ${result.error}`, 'error');
        } else {
          Toast.show(`Renamed to ${newName}`, 'success');
        }
        this.refreshFolder(parentDir, fileInfo.projectId);
      } catch (err) {
        Toast.show(`Rename failed: ${err.message}`, 'error');
        this.refreshFolder(parentDir, fileInfo.projectId);
      }
    };

    let committed = false;
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        e.stopPropagation();
        committed = true;
        commitRename();
      } else if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        committed = true;
        this.refreshFolder(parentDir, fileInfo.projectId);
      }
    });
    input.addEventListener('blur', () => {
      if (!committed) {
        committed = true;
        commitRename();
      }
    });
    // Prevent click from propagating (opening the file)
    input.addEventListener('click', (e) => e.stopPropagation());
  }

  _selectTreeItem(element, fileInfo) {
    this._deselectTreeItem();
    element.classList.add('tree-item-selected');
    this.selectedTreeItem = { ...fileInfo, element };
  }

  _deselectTreeItem() {
    if (this.selectedTreeItem && this.selectedTreeItem.element) {
      this.selectedTreeItem.element.classList.remove('tree-item-selected');
    }
    this.selectedTreeItem = null;
  }

  closeContextMenu() {
    if (this.activeContextMenu) {
      this.activeContextMenu.remove();
      this.activeContextMenu = null;
    }
  }

  confirmDeleteProject(project) {
    const modal = new Modal({
      title: 'Delete Project',
      content: `<p class="text-slate-300">Are you sure you want to delete "<strong>${project.name}</strong>"?</p><p class="text-sm text-slate-500 mt-2">All todos, notes, and time logs will be permanently deleted. This action cannot be undone.</p>`,
      confirmText: 'Delete',
      onConfirm: async () => {
        try {
          await window.api.projects.delete(project.id);
          const deleteCacheKey = project.ssh_host ? `__remote__:${project.id}` : project.path;
          this.dirCache.delete(deleteCacheKey);
          this.expandedProjects.delete(project.id);
          const projects = await window.api.projects.list();
          store.setState({ projects, selectedProjectId: null });
          modal.close();
          Toast.show('Project deleted', 'info');
          if (this.onNavigate) this.onNavigate('dashboard');
        } catch (e) {
          Toast.show('Failed to delete project', 'error');
        }
      },
    });
    modal.open();
    const confirmBtn = modal.overlay.querySelector('.modal-confirm-btn');
    if (confirmBtn) {
      confirmBtn.className = 'text-sm px-4 py-2 rounded-lg bg-red-600 text-white hover:bg-red-700 transition-all';
    }
  }

  listenToStore() {
    store.on('change:projects', () => this.renderProjects());
    store.on('change:selectedProjectId', () => this.renderProjects());
    store.on('change:searchQuery', () => this.renderProjects());
    store.on('change:currentView', (view) => this.setActiveNav(view));
  }

  async loadProjects() {
    try {
      const projects = await window.api.projects.list();
      store.setState({ projects });
    } catch (e) {
      console.error('Failed to load projects:', e);
    }
  }

  renderProjects() {
    const listEl = this.container.querySelector('.sidebar-projects');
    const countEl = this.container.querySelector('.sidebar-project-count');
    const { projects, selectedProjectId, searchQuery } = store.getState();

    let filtered = projects;
    if (searchQuery) {
      const q = searchQuery.toLowerCase();
      filtered = projects.filter(p =>
        p.name.toLowerCase().includes(q) || (p.description || '').toLowerCase().includes(q)
      );
    }

    const activeProjects = filtered.filter(p => p.status !== 'archived');
    countEl.textContent = `${activeProjects.length}`;

    listEl.innerHTML = '';
    activeProjects.forEach(p => {
      const wrapper = document.createElement('div');

      const item = document.createElement('div');
      item.className = `sidebar-project-item ${p.id === selectedProjectId ? 'active' : ''}`;

      const isExpanded = this.expandedProjects.has(p.id);
      const hasFiles = p.path || p.ssh_host;
      const toggleIcon = hasFiles ? `<span class="docs-toggle ${isExpanded ? 'expanded' : ''}" data-project-id="${p.id}" title="Files">›</span>` : '';

      item.innerHTML = `
        <span class="project-dot" style="background: ${p.color || '#6366f1'}"></span>
        <span class="truncate flex-1">${p.icon || ''} ${p.name}</span>
        ${p.ssh_host ? '<span class="ssh-badge" title="SSH Remote">SSH</span>' : ''}
        <span class="badge badge-${p.status} text-[10px]">${this.statusLabel(p.status)}</span>
        ${toggleIcon}
      `;

      // Project name click → detail
      item.addEventListener('click', (e) => {
        if (e.target.classList.contains('docs-toggle')) return;
        if (this.onNavigate) this.onNavigate('project-detail', { projectId: p.id });
      });

      // Right-click → context menu
      item.addEventListener('contextmenu', (e) => {
        const folderPath = (p.path && !p.ssh_host) ? p.path : null;
        this.showContextMenu(e, folderPath, p);
      });

      // File tree toggle click
      const toggle = item.querySelector('.docs-toggle');
      if (toggle) {
        toggle.addEventListener('click', (e) => {
          e.stopPropagation();
          this.toggleProjectTree(p.id, p.path, wrapper, p);
        });
      }

      // Drag-to-reorder projects
      item.setAttribute('draggable', 'true');
      item.addEventListener('dragstart', (e) => {
        this.draggedProjectId = p.id;
        item.classList.add('dragging');
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData('text/plain', p.id);
      });
      item.addEventListener('dragend', () => {
        this.draggedProjectId = null;
        item.classList.remove('dragging');
        this._clearDropIndicators(listEl);
      });
      item.addEventListener('dragover', (e) => {
        // Project reorder (internal drag)
        if (this.draggedProjectId && this.draggedProjectId !== p.id) {
          e.preventDefault();
          e.dataTransfer.dropEffect = 'move';
          this._clearDropIndicators(listEl);
          const rect = item.getBoundingClientRect();
          const midY = rect.top + rect.height / 2;
          item.classList.add(e.clientY < midY ? 'drop-above' : 'drop-below');
          return;
        }
        // Tree item move to project root
        if (this.draggedTreeItem && this.draggedTreeItem.projectId === p.id && (p.path || p.ssh_host)) {
          e.preventDefault();
          e.stopPropagation();
          e.dataTransfer.dropEffect = 'move';
          item.classList.add('drag-over');
          return;
        }
        // Finder file drop onto project root
        if (!this.draggedProjectId && !this.draggedTreeItem && (p.path || p.ssh_host)) {
          e.preventDefault();
          e.stopPropagation();
          e.dataTransfer.dropEffect = 'copy';
          item.classList.add('drag-over');
        }
      });
      item.addEventListener('dragleave', () => {
        item.classList.remove('drop-above', 'drop-below', 'drag-over');
      });
      item.addEventListener('drop', async (e) => {
        // Project reorder
        if (this.draggedProjectId && this.draggedProjectId !== p.id) {
          const position = item.classList.contains('drop-above') ? 'above' : 'below';
          this._clearDropIndicators(listEl);
          item.classList.remove('drag-over');
          e.preventDefault();
          e.stopPropagation();
          await this.reorderProject(this.draggedProjectId, p.id, activeProjects, position);
          this.draggedProjectId = null;
          return;
        }
        // Tree item move to project root
        if (this.draggedTreeItem && this.draggedTreeItem.projectId === p.id) {
          item.classList.remove('drag-over');
          const isRemote = !!p.ssh_host;
          const rootPath = isRemote ? (p.ssh_remote_path || '/') : p.path;
          if (!rootPath) return;
          e.preventDefault();
          e.stopPropagation();
          await this._handleTreeItemMove(this.draggedTreeItem, rootPath);
          this.draggedTreeItem = null;
          return;
        }
        // Finder file drop onto project root
        item.classList.remove('drag-over');
        if (this.draggedProjectId || this.draggedTreeItem) return;
        const droppedFiles = e.dataTransfer.files;
        if (!droppedFiles || droppedFiles.length === 0) return;
        e.preventDefault();
        e.stopPropagation();
        const isRemote = !!p.ssh_host;
        const rootPath = isRemote ? (p.ssh_remote_path || '/') : p.path;
        if (!rootPath) return;
        await this._handleFileDrop(droppedFiles, rootPath, p.id, isRemote);
      });

      wrapper.appendChild(item);

      // Render expanded file tree if cached
      const projectIsRemote = !!p.ssh_host;
      const cacheKey = projectIsRemote ? `__remote__:${p.id}` : p.path;
      if (isExpanded && this.dirCache.has(cacheKey)) {
        const rootEntries = this.dirCache.get(cacheKey);
        const treeEl = this.renderFileTree(rootEntries, p.id, p.path, 0, projectIsRemote);
        wrapper.appendChild(treeEl);
      }

      listEl.appendChild(wrapper);
    });
  }

  async _handleTreeItemMove(draggedItem, destFolderPath) {
    const { absolutePath, name, projectId, remote } = draggedItem;
    const sep = '/';
    const destPath = destFolderPath + sep + name;

    // Prevent moving into itself
    if (destFolderPath.startsWith(absolutePath + sep)) {
      Toast.show('Cannot move a folder into itself', 'error');
      return;
    }
    if (absolutePath === destPath) return;

    try {
      let result;
      if (remote) {
        result = await window.api.remote.moveFile(projectId, absolutePath, destPath);
      } else {
        result = await window.api.files.move(absolutePath, destPath);
      }
      if (result && result.error) {
        Toast.show(`Move failed: ${result.error}`, 'error');
      } else {
        Toast.show(`Moved ${name}`, 'success');
        // Evict any cached entries under the old path so stale contents
        // don't shadow a future fetch.
        this._evictCachedDescendants(absolutePath);
        // Refresh both source's parent and destination folder.
        const srcParent = absolutePath.substring(0, absolutePath.lastIndexOf(sep));
        if (srcParent && srcParent !== destFolderPath) {
          await this.refreshFolder(srcParent, projectId);
        }
        await this.refreshFolder(destFolderPath, projectId);
      }
    } catch (err) {
      Toast.show(`Move failed: ${err.message}`, 'error');
    }
  }

  async _handleFileDrop(files, destDir, projectId, remote) {
    for (const file of files) {
      const fileName = file.name;
      if (remote) {
        try {
          const base64 = await this._readFileAsBase64(file);
          const remoteDest = destDir + '/' + fileName;
          const result = await window.api.remote.uploadBinary(projectId, remoteDest, base64);
          if (result && result.error) {
            Toast.show(`Upload failed: ${result.error}`, 'error');
          } else {
            Toast.show(`Uploaded ${fileName}`, 'success');
            this.refreshFolder(destDir, projectId);
          }
        } catch (err) {
          Toast.show(`Upload failed: ${err.message}`, 'error');
        }
      } else {
        try {
          const srcPath = window.api.files.getFilePath(file);
          if (!srcPath) {
            Toast.show(`Copy failed: cannot access file path`, 'error');
            continue;
          }
          const destPath = destDir + '/' + fileName;
          const result = await window.api.files.copyTo(srcPath, destPath);
          if (result && result.error) {
            Toast.show(`Copy failed: ${result.error}`, 'error');
          } else {
            Toast.show(`Copied ${fileName}`, 'success');
            this.refreshFolder(destDir, projectId);
          }
        } catch (err) {
          Toast.show(`Copy failed: ${err.message}`, 'error');
        }
      }
    }
  }

  _readFileAsBase64(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result.split(',')[1]);
      reader.onerror = () => reject(new Error('Failed to read file'));
      reader.readAsDataURL(file);
    });
  }

  _clearDropIndicators(container) {
    container.querySelectorAll('.drop-above, .drop-below').forEach(el => {
      el.classList.remove('drop-above', 'drop-below');
    });
  }

  async reorderProject(draggedId, targetId, projectList, position = 'above') {
    const ids = projectList.map(p => p.id);
    const fromIdx = ids.indexOf(draggedId);
    let toIdx = ids.indexOf(targetId);
    if (fromIdx === -1 || toIdx === -1) return;

    // Remove dragged item first
    ids.splice(fromIdx, 1);
    // Recalculate target index after removal
    toIdx = ids.indexOf(targetId);
    // Insert above or below the target
    const insertIdx = position === 'below' ? toIdx + 1 : toIdx;
    ids.splice(insertIdx, 0, draggedId);

    // Update sort_order for all projects
    try {
      await Promise.all(ids.map((id, i) =>
        window.api.projects.update(id, { sort_order: i })
      ));
      const projects = await window.api.projects.list();
      store.setState({ projects });
    } catch (e) {
      console.error('Failed to reorder projects:', e);
    }
  }

  async toggleProjectTree(projectId, projectPath, wrapper, project) {
    if (this.expandedProjects.has(projectId)) {
      this.expandedProjects.delete(projectId);
      const tree = wrapper.querySelector('.sidebar-docs-tree');
      if (tree) tree.remove();
      const toggle = wrapper.querySelector('.docs-toggle');
      if (toggle) toggle.classList.remove('expanded');
      // Stop watching when collapsed (local projects only)
      if (projectPath && !(project && project.ssh_host)) {
        window.api.watcher.stop(projectId);
      }
      return;
    }

    this.expandedProjects.add(projectId);
    // Start watching when expanded (local projects only)
    if (projectPath && !(project && project.ssh_host)) {
      window.api.watcher.start(projectId, projectPath);
    }
    const toggle = wrapper.querySelector('.docs-toggle');
    if (toggle) toggle.classList.add('expanded');

    const isRemote = project && !!project.ssh_host;

    const cacheKey = isRemote ? `__remote__:${projectId}` : projectPath;

    if (!this.dirCache.has(cacheKey)) {
      try {
        if (isRemote) {
          let remotePath = project.ssh_remote_path || '';
          if (!remotePath) {
            const homeDir = await window.api.remote.homeDir(projectId);
            remotePath = (homeDir && !homeDir.error) ? homeDir : '/';
          }
          const result = await window.api.remote.listFiles(projectId, remotePath);
          if (result && result.error) throw new Error(result.error);
          this.dirCache.set(cacheKey, Array.isArray(result) ? result : []);
        } else {
          const entries = await window.api.files.listDir(projectPath);
          this.dirCache.set(cacheKey, entries);
        }
      } catch (e) {
        console.error('Failed to load project root:', e);
        this.dirCache.set(cacheKey, []);
        // Show error in tree
        const errEl = document.createElement('div');
        errEl.className = 'sidebar-docs-tree';
        errEl.innerHTML = `<div class="sidebar-docs-item empty" style="padding-left:2rem;font-size:0.7rem;color:#f87171;">${isRemote ? 'SSH connection failed' : 'Error'}: ${e.message || 'Unknown'}</div>`;
        wrapper.appendChild(errEl);
        return;
      }
    }

    const files = this.dirCache.get(cacheKey);
    if (files.length === 0) {
      const empty = document.createElement('div');
      empty.className = 'sidebar-docs-tree';
      empty.innerHTML = `<div class="sidebar-docs-item empty" style="padding-left:2rem;font-size:0.7rem;color:var(--color-text-secondary);">(empty)</div>`;
      wrapper.appendChild(empty);
      return;
    }

    const treeEl = this.renderFileTree(files, projectId, projectPath, 0, isRemote);
    wrapper.appendChild(treeEl);
  }

  renderFileTree(files, projectId, projectPath, depth = 0, remote = false) {
    const tree = document.createElement('div');
    if (depth === 0) tree.className = 'sidebar-docs-tree';

    files.forEach(f => {
      if (f.isDirectory) {
        const folderItem = document.createElement('div');
        folderItem.className = 'sidebar-docs-item sidebar-folder-item';
        folderItem.style.paddingLeft = `${1.5 + depth * 0.75}rem`;
        folderItem.dataset.abs = f.absolutePath;
        folderItem.dataset.depth = String(depth);

        const isFolderExpanded = this.expandedFolders.has(f.absolutePath);
        folderItem.innerHTML = `<span class="folder-toggle ${isFolderExpanded ? 'expanded' : ''}">▸</span><span class="docs-folder-icon">📁</span> <span class="folder-name">${f.name}</span>`;

        // Click → toggle folder expand/collapse
        folderItem.addEventListener('click', async (e) => {
          e.stopPropagation();
          const childrenContainer = folderItem.nextElementSibling;
          const toggleEl = folderItem.querySelector('.folder-toggle');
          if (this.expandedFolders.has(f.absolutePath)) {
            this.expandedFolders.delete(f.absolutePath);
            if (childrenContainer && childrenContainer.classList.contains('sidebar-folder-children')) {
              childrenContainer.style.display = 'none';
            }
            if (toggleEl) toggleEl.classList.remove('expanded');
          } else {
            this.expandedFolders.add(f.absolutePath);
            if (toggleEl) toggleEl.classList.add('expanded');

            // Lazy-load children for both local and remote on first expand.
            if (childrenContainer && childrenContainer.children.length === 0) {
              childrenContainer.innerHTML = '<div class="text-xs text-slate-500" style="padding-left:2rem;">Loading...</div>';
              childrenContainer.style.display = '';
              try {
                let children;
                if (remote) {
                  const res = await window.api.remote.listFiles(projectId, f.absolutePath);
                  children = (res && !res.error) ? res : [];
                } else {
                  children = await window.api.files.listDir(f.absolutePath);
                }
                this.dirCache.set(f.absolutePath, children);
                childrenContainer.innerHTML = '';
                if (children.length > 0) {
                  const childTree = this.renderFileTree(children, projectId, projectPath, depth + 1, remote);
                  childrenContainer.appendChild(childTree);
                } else {
                  childrenContainer.innerHTML = '<div class="text-xs text-slate-500" style="padding-left:2rem;">(empty)</div>';
                }
              } catch (err) {
                childrenContainer.innerHTML = `<div class="text-xs text-red-400" style="padding-left:2rem;">Error: ${err.message}</div>`;
              }
              return;
            }

            if (childrenContainer && childrenContainer.classList.contains('sidebar-folder-children')) {
              childrenContainer.style.display = '';
            }
          }
        });

        // Click also selects this folder
        folderItem.addEventListener('click', () => {
          this._selectTreeItem(folderItem, { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: true });
        }, true);

        // Right-click → context menu with create/rename/delete options
        folderItem.addEventListener('contextmenu', (e) => {
          const { projects } = store.getState();
          const proj = projects.find(p => p.id === projectId);
          const fileInfo = { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: true, element: folderItem };
          this._selectTreeItem(folderItem, fileInfo);
          this.showContextMenu(e, remote ? null : f.absolutePath, proj, fileInfo);
        });

        // Make folder draggable within tree
        folderItem.setAttribute('draggable', 'true');
        folderItem.addEventListener('dragstart', (e) => {
          e.stopPropagation();
          this.draggedTreeItem = { absolutePath: f.absolutePath, name: f.name, projectId, remote };
          e.dataTransfer.effectAllowed = 'move';
          e.dataTransfer.setData('application/x-tree-item', f.absolutePath);
          folderItem.classList.add('dragging');
        });
        folderItem.addEventListener('dragend', () => {
          this.draggedTreeItem = null;
          folderItem.classList.remove('dragging');
        });

        // Drag & drop: accept tree items or Finder files
        folderItem.addEventListener('dragover', (e) => {
          if (this.draggedProjectId) return;
          // Internal tree move
          if (this.draggedTreeItem) {
            if (this.draggedTreeItem.absolutePath === f.absolutePath) return; // can't drop on self
            e.preventDefault();
            e.stopPropagation();
            e.dataTransfer.dropEffect = 'move';
            folderItem.classList.add('drag-over');
            return;
          }
          // External file drop from Finder
          e.preventDefault();
          e.stopPropagation();
          e.dataTransfer.dropEffect = 'copy';
          folderItem.classList.add('drag-over');
        });
        folderItem.addEventListener('dragleave', (e) => {
          e.stopPropagation();
          folderItem.classList.remove('drag-over');
        });
        folderItem.addEventListener('drop', async (e) => {
          folderItem.classList.remove('drag-over');
          if (this.draggedProjectId) return;

          // Internal tree item move
          if (this.draggedTreeItem && this.draggedTreeItem.absolutePath !== f.absolutePath) {
            e.preventDefault();
            e.stopPropagation();
            await this._handleTreeItemMove(this.draggedTreeItem, f.absolutePath);
            this.draggedTreeItem = null;
            return;
          }

          // External file drop from Finder
          const droppedFiles = e.dataTransfer.files;
          if (!droppedFiles || droppedFiles.length === 0) return;
          e.preventDefault();
          e.stopPropagation();
          await this._handleFileDrop(droppedFiles, f.absolutePath, projectId, remote);
        });

        tree.appendChild(folderItem);

        // Render children container
        const childrenContainer = document.createElement('div');
        childrenContainer.className = 'sidebar-folder-children';
        if (!isFolderExpanded) childrenContainer.style.display = 'none';
        // If this folder's children are already cached, render them inline
        // instead of waiting for click-to-expand. Lets refreshFolder + a re-render
        // surface updates immediately.
        const cachedChildren = this.dirCache.get(f.absolutePath);
        if (cachedChildren && isFolderExpanded) {
          if (cachedChildren.length > 0) {
            const childTree = this.renderFileTree(cachedChildren, projectId, projectPath, depth + 1, remote);
            childrenContainer.appendChild(childTree);
          } else {
            childrenContainer.innerHTML = '<div class="text-xs text-slate-500" style="padding-left:2rem;">(empty)</div>';
          }
        }
        tree.appendChild(childrenContainer);
      } else {
        const item = document.createElement('div');
        const isText = isTextFile(f.name);
        const isPdf = isPdfFile(f.name);
        const isClickable = isText || isPdf;
        item.className = `sidebar-docs-item sidebar-file-item ${isClickable ? '' : 'file-disabled'}`;
        item.style.paddingLeft = `${1.5 + depth * 0.75}rem`;

        const icon = isText ? getFileIcon(f.name) : (isPdf ? '📕' : '📎');
        item.innerHTML = `<span class="docs-file-icon">${icon}</span> ${f.name}`;

        if (isText) {
          item.addEventListener('click', () => {
            this._selectTreeItem(item, { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: false });
            if (this.onNavigate) {
              this.onNavigate('docs-editor', { projectId, filePath: f.absolutePath, projectPath, remote });
            }
          });
        } else if (isPdf) {
          item.addEventListener('click', () => {
            this._selectTreeItem(item, { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: false });
            if (this.onNavigate) {
              this.onNavigate('pdf-viewer', { projectId, filePath: f.absolutePath, projectPath, remote });
            }
          });
        } else if (!remote) {
          item.addEventListener('click', () => {
            this._selectTreeItem(item, { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: false });
            window.api.shell.revealInFinder(f.absolutePath);
          });
        } else {
          item.addEventListener('click', () => {
            this._selectTreeItem(item, { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: false });
          });
        }

        // Right-click → context menu for files
        item.addEventListener('contextmenu', (e) => {
          const { projects } = store.getState();
          const proj = projects.find(p => p.id === projectId);
          const fileInfo = { absolutePath: f.absolutePath, name: f.name, projectId, remote, isDirectory: false, element: item };
          this._selectTreeItem(item, fileInfo);
          this.showContextMenu(e, remote ? null : f.absolutePath, proj, fileInfo);
        });

        // Make file draggable within tree
        item.setAttribute('draggable', 'true');
        item.addEventListener('dragstart', (e) => {
          e.stopPropagation();
          this.draggedTreeItem = { absolutePath: f.absolutePath, name: f.name, projectId, remote };
          e.dataTransfer.effectAllowed = 'move';
          e.dataTransfer.setData('application/x-tree-item', f.absolutePath);
          item.classList.add('dragging');
        });
        item.addEventListener('dragend', () => {
          this.draggedTreeItem = null;
          item.classList.remove('dragging');
        });

        tree.appendChild(item);
      }
    });

    return tree;
  }

  setActiveNav(view) {
    this.container.querySelectorAll('.sidebar-nav-item').forEach(item => {
      item.classList.toggle('active', item.dataset.view === view);
    });
  }

  statusLabel(status) {
    const labels = { active: 'Active', paused: 'Paused', completed: 'Done', archived: 'Archived' };
    return labels[status] || status;
  }

  _openLicensesModal() {
    const licenses = [
      { name: 'Electron', url: 'https://github.com/electron/electron', license: 'MIT' },
      { name: 'whisper.cpp', url: 'https://github.com/ggml-org/whisper.cpp', license: 'MIT' },
      { name: 'OpenAI Whisper (Model)', url: 'https://github.com/openai/whisper', license: 'MIT' },
      { name: 'sherpa-onnx-node', url: 'https://github.com/k2-fsa/sherpa-onnx', license: 'Apache-2.0' },
      { name: '3D-Speaker / ERes2Net (Model)', url: 'https://github.com/modelscope/3D-Speaker', license: 'Apache-2.0' },
      { name: 'better-sqlite3', url: 'https://github.com/WiseLibs/better-sqlite3', license: 'MIT' },
      { name: 'node-pty', url: 'https://github.com/microsoft/node-pty', license: 'MIT' },
      { name: 'xterm.js', url: 'https://github.com/xtermjs/xterm.js', license: 'MIT' },
      { name: 'ssh2', url: 'https://github.com/mscdex/ssh2', license: 'MIT' },
      { name: 'uuid', url: 'https://github.com/uuidjs/uuid', license: 'MIT' },
      { name: 'electron-updater', url: 'https://github.com/electron-userland/electron-builder', license: 'MIT' },
    ];

    const rows = licenses.map(l => `
      <tr class="border-b border-slate-700/50">
        <td class="py-2 pr-3 text-sm text-slate-200">${l.name}</td>
        <td class="py-2 pr-3"><span class="text-xs px-2 py-0.5 rounded-full ${l.license === 'MIT' ? 'bg-emerald-600/20 text-emerald-400' : 'bg-blue-600/20 text-blue-400'}">${l.license}</span></td>
        <td class="py-2 text-xs text-slate-500 truncate" style="max-width:200px;">
          <a href="#" class="license-link hover:text-indigo-400 transition-colors" data-url="${l.url}">${l.url.replace('https://github.com/', '')}</a>
        </td>
      </tr>
    `).join('');

    const content = document.createElement('div');
    content.innerHTML = `
      <p class="text-xs text-slate-400 mb-3">This app uses the following open source software.</p>
      <div style="max-height:360px;overflow-y:auto;">
        <table class="w-full">
          <thead>
            <tr class="border-b border-slate-600 text-left">
              <th class="pb-2 text-xs font-medium text-slate-400">Name</th>
              <th class="pb-2 text-xs font-medium text-slate-400">License</th>
              <th class="pb-2 text-xs font-medium text-slate-400">Repository</th>
            </tr>
          </thead>
          <tbody>${rows}</tbody>
        </table>
      </div>
      <p class="text-xs text-slate-500 mt-3">MIT and Apache-2.0 licenses permit commercial use, modification, and redistribution.</p>
    `;

    const modal = new Modal({
      title: '📄 Open Source Licenses',
      content,
      confirmText: 'Close',
      showCancel: false,
      onConfirm: () => modal.close(),
    });
    modal.open();

    // Open links in external browser
    requestAnimationFrame(() => {
      content.querySelectorAll('.license-link').forEach(link => {
        link.addEventListener('click', (e) => {
          e.preventDefault();
          window.api.shell.openExternal(link.dataset.url);
        });
      });
    });
  }
}
