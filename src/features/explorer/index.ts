export { ExplorerPage } from './components/ExplorerPage';
// What Review reads of Explorer: the folders picked there, to offer the ones that are repositories.
export { useExplorerFolders, type ExplorerFolder } from './hooks/useExplorerFolders';
// Review opens the repository's folder index when it opens a review, so its chat can search the code by meaning.
export { useExplorerIndexCommands } from './api/queries';
