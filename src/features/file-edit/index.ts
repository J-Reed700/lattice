// Editing a file in a folder on disk, shared by Explorer and Review: the file as it can be edited, the unsaved work
// kept outside the editor, saving against the version the editor started from, and the questions that ask.
// Both screens use this folder through this file only (see eslint.config.js).
export { useFileForEdit, useSaveFile } from './api/queries';
export { dirtyPaths } from './stores/bufferStore';
export { useDirtyPaths, useFileBuffer, type FileBuffer } from './hooks/useFileBuffer';
export { confirmLeaving, useUnsavedGuard } from './hooks/useUnsavedGuard';
export { editingExtension, readOnlyExtension, type EditingOptions } from './editor/editingExtension';
export { EditToggle, type EditToggleProps } from './components/EditToggle';
export { FileEditDialogs } from './components/FileEditDialogs';
export { whyNotEditable } from './model/editability';
export { toEditorText } from './model/lineText';
export { replaceLines } from './model/replaceLines';
export { isEditable, type FileVersion, type NotEditable, type SaveResult } from './model/types';
// The window closing, and the screens' editors that hand over their text before it is asked about.
export { WindowCloseGuard } from './components/WindowCloseGuard';
export { registerEditorFlush } from './stores/editorFlush';
