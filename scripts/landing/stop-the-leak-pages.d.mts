export type ExerciseLocale = "en" | "es";
export const EXERCISE_LOCALES: readonly ExerciseLocale[];
export function exercisePagePath(locale: ExerciseLocale): string;
export function generateExercisePage(locale: ExerciseLocale): string;
export function writeExercisePages(): void;
