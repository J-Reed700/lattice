/** Where Review lives: `/review`, with the review or the repository in the query. */
const withParam = (name: 'review' | 'root', value: string) => `/review?${new URLSearchParams({ [name]: value }).toString()}`;

/** A review, open. */
export const reviewPath = (reviewId: string): string => withParam('review', reviewId);

/** The start screen with a repository chosen. */
export const repositoryPath = (root: string): string => withParam('root', root);

/** The start screen. */
export const REVIEW_START_PATH = '/review';
