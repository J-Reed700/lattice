#!/usr/bin/env python3
"""Offline fixture validation used by CI; no model or credentials required."""
import json
from pathlib import Path
from rag_eval import validate_dataset
from eval_integrity import validate_expectations
from shipped_path_eval import validate_questions
import terse_slice
import course_eval_grading
import tutor_eval
import explorer_eval
import journal_eval
import flashcard_eval
import sourcing_eval
import voice_eval


def main():
    root = Path(__file__).resolve().parents[1] / 'evals/retrieval'
    datasets = {}
    for path in sorted(root.glob('*.json')):
        data = json.loads(path.read_text(encoding="utf-8"))
        if 'documents' in data:
            validate_dataset(data)
            datasets[path.stem] = data
            print(f'{path.name}: {len(data["queries"])} queries validated')
    for path in sorted(root.glob('*-answers.json')):
        stem = path.stem.removesuffix('-answers')
        if stem not in datasets:
            raise ValueError(f'No dataset for {path.name}')
        validate_expectations(datasets[stem], json.loads(path.read_text(encoding="utf-8")))
        print(f'{path.name}: answer labels validated')
    # Desktop-path question sets name their corpus; every rubric fact must
    # occur in the documents it expects to be cited.
    for path in sorted(root.glob('desktop-path-*.json')):
        questions = json.loads(path.read_text(encoding="utf-8"))
        corpus = json.loads((root.parents[1] / questions['corpus']).read_text(encoding="utf-8"))
        problems = validate_questions(questions, corpus)
        if problems:
            raise ValueError(f'{path.name}: ' + '; '.join(problems))
        print(f'{path.name}: {len(questions["items"])} desktop-path items validated')
    # Terse slices restate a source fixture's queries; each must cover every
    # eligible source query once, in new words.
    for path in sorted(root.glob('*-terse.json')):
        report = terse_slice.check(*terse_slice.load(path))
        if report['problems']:
            raise ValueError(f'{path.name}: ' + '; '.join(report['problems']))
        print(f'{path.name}: {report["queries"]} terse queries validated')
    # The course eval's quiz grading sets: rows, bank, recomputed expected grades and frozen hashes.
    for name, problems in course_eval_grading.validate().items():
        if problems:
            raise ValueError(f'{name}: ' + '; '.join(problems))
        print(f'{name}: quiz grading set validated')
    # The tutor eval's synthetic course and its scripted sessions.
    tutor = root.parent / 'tutor'
    course = json.loads((tutor / 'course-v1.json').read_text(encoding='utf-8'))
    sessions = json.loads((tutor / 'sessions-v1.json').read_text(encoding='utf-8'))
    problems = tutor_eval.validate_course(course) + tutor_eval.validate_sessions(sessions, course)
    if problems:
        raise ValueError('evals/tutor: ' + '; '.join(problems))
    print(f'evals/tutor: {len(sessions["sessions"])} sessions validated')

    # Explorer codebase Q&A, journals, flashcard study, web sourcing, and voice eval datasets.
    explorer_stats = explorer_eval.validate_dataset(explorer_eval.DEFAULT_DATASET, explorer_eval.DEFAULT_CORPUS)
    print(f'evals/explorer/tasks-v1.json: {explorer_stats["tasks"]} tasks validated')

    journals_data = journal_eval.validate_dataset(journal_eval.DEFAULT_DATASET)
    print(f'evals/journals/entries-v1.json: {len(journals_data["cases"])} cases validated')

    study_data = flashcard_eval.validate_dataset(flashcard_eval.DEFAULT_DATASET)
    print(f'evals/study/flashcard-sources-v1.json: {len(study_data["sources"])} sources validated')

    sourcing_data = sourcing_eval.load_dataset(sourcing_eval.DEFAULT_DATASET)
    sourcing_problems = sourcing_eval.validate_dataset(sourcing_data)
    if sourcing_problems:
        raise ValueError('evals/sourcing/cases-v1.json: ' + '; '.join(sourcing_problems))
    print(f'evals/sourcing/cases-v1.json: {len(sourcing_data["cases"])} cases validated')

    voice_data = voice_eval.load_dataset(voice_eval.DEFAULT_DATASET)
    voice_problems = voice_eval.validate_dataset(voice_data)
    if voice_problems:
        raise ValueError('evals/voice/cases-v1.json: ' + '; '.join(voice_problems))
    print(
        f'evals/voice/cases-v1.json: {len(voice_data["stt_cases"])} STT and '
        f'{len(voice_data["tts_chunking_cases"])} TTS cases validated'
    )


if __name__ == '__main__':
    main()
