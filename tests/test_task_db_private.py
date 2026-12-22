"""The task database holds what was asked: only this user may read it."""


def test_the_task_database_is_private(tmp_path, monkeypatch):
    from opendive import tasks, winacl

    protected = []
    monkeypatch.setattr(winacl, "protect", protected.append)
    tasks.TaskStore(tmp_path / "tasks.sqlite").close()
    assert tmp_path / "tasks.sqlite" in protected
