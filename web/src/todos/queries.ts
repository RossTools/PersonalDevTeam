// Todos: their query keys, shared by the list, its writes and the draft that saves one.

export const todoKeys = {
  all: ['todos'] as const,
  /** One scope's list: every project's, or one project's (its own latest done). */
  list: (projectId: string | null) => ['todos', projectId ?? 'all'] as const,
};
