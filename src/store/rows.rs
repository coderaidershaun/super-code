//! Provides one reader for each kind of record, to support SQLite and Postgres
//! so that the same fields and JSON defaults reach callers from either store.

use crate::vendors::Interruption;
use postgres::types::FromSqlOwned;
use rusqlite::types::FromSql;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{
    CheckRecord, CleanStep, JobRecord, Message, OpenHalt, PacketRecord, RawLine, RunRecord,
    Session, StepUp,
};

/// Both drivers read scalar columns directly. SQLite stores JSON as text,
/// Postgres as jsonb. Missing columns and SQL type errors must still reach the
/// caller even when we tolerate malformed JSON in an older record.
pub(super) trait Row {
    type Error;

    fn column<T: FromSql + FromSqlOwned>(&self, name: &str) -> Result<T, Self::Error>;
    fn list<T: DeserializeOwned>(&self, name: &str) -> Result<Vec<T>, Self::Error>;
    fn optional_json<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, Self::Error>;
}

impl Row for rusqlite::Row<'_> {
    type Error = rusqlite::Error;

    fn column<T: FromSql + FromSqlOwned>(&self, name: &str) -> Result<T, Self::Error> {
        self.get(name)
    }

    fn list<T: DeserializeOwned>(&self, name: &str) -> Result<Vec<T>, Self::Error> {
        let text: String = self.get(name)?;
        Ok(serde_json::from_str(&text).unwrap_or_default())
    }

    fn optional_json<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, Self::Error> {
        let text: Option<String> = self.get(name)?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }
}

impl Row for postgres::Row {
    type Error = postgres::Error;

    fn column<T: FromSql + FromSqlOwned>(&self, name: &str) -> Result<T, Self::Error> {
        self.try_get(name)
    }

    fn list<T: DeserializeOwned>(&self, name: &str) -> Result<Vec<T>, Self::Error> {
        let value: Value = self.try_get(name)?;
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    fn optional_json<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, Self::Error> {
        let value: Option<Value> = self.try_get(name)?;
        Ok(value.and_then(|value| serde_json::from_value(value).ok()))
    }
}

fn interruption<R: Row>(row: &R) -> Result<Option<Interruption>, R::Error> {
    let reason: Option<String> = row.column("interruption")?;
    Ok(reason.as_deref().and_then(Interruption::from_stored))
}

pub(super) fn run<R: Row>(row: &R) -> Result<RunRecord, R::Error> {
    Ok(RunRecord {
        run: row.column("id")?,
        purpose: row.column("purpose")?,
        label: row.column("label")?,
        status: row.column("status")?,
        interruption: interruption(row)?,
        vendor: row.column("vendor")?,
        model: row.column("model")?,
        effort: row.column("effort")?,
        config: row.column("config")?,
        config_file: row.column("config_file")?,
        overridden: row.optional_json("overridden")?,
        skills: row.list("skills")?,
        skills_version: row.column("skills_version")?,
        inexact: row.column("inexact")?,
        model_reported: row.column("model_reported")?,
        session_id: row.column("session_id")?,
        native_session_ids: row.list("native_session_ids")?,
        resumed_from: row.column("resumed_from")?,
        exit_code: row.column("exit_code")?,
        started_at: row.column("started_at")?,
        ended_at: row.column("ended_at")?,
        duration_ms: row.column("duration_ms")?,
        elapsed_ms: row.column("elapsed_ms")?,
        tokens_input: row.column("tokens_input")?,
        tokens_output: row.column("tokens_output")?,
        tokens_cache_read: row.column("tokens_cache_read")?,
        tokens_cache_write: row.column("tokens_cache_write")?,
        tokens_reasoning: row.column("tokens_reasoning")?,
        tokens_from: row.column("tokens_from")?,
        cost_usd: row.column("cost_usd")?,
        cwd: row.column("cwd")?,
        command: row.list("command")?,
        prompt: row.column("prompt")?,
        final_message: row.column("final_message")?,
        parent: row.column("parent")?,
        recorder_pid: row.column("recorder_pid")?,
        job: row.column("job")?,
        packet: row.column("packet")?,
        step: row.column("step")?,
        skills_from: row.column("skills_from")?,
        role: row.column("role")?,
        why: row.column("why")?,
        skills_read: row.optional_json("skills_read")?.unwrap_or_default(),
    })
}

pub(super) fn raw_line<R: Row>(row: &R) -> Result<RawLine, R::Error> {
    Ok(RawLine {
        seq: row.column("seq")?,
        at: row.column("at")?,
        stream: row.column("stream")?,
        line: row.column("line")?,
    })
}

pub(super) fn job<R: Row>(row: &R) -> Result<JobRecord, R::Error> {
    Ok(JobRecord {
        id: row.column("id")?,
        dir: row.column("dir")?,
        status: row.column("status")?,
        confirmed_hash: row.column("confirmed_hash")?,
        said: row.column("said")?,
        base: row.column("base")?,
        merged_tree: row.column("merged_tree")?,
        stop_reason: row.column("stop_reason")?,
        policy_hash: row.column("policy_hash")?,
        table_hash: row.column("table_hash")?,
        apply_mode: row.column("apply_mode")?,
        lead: row.optional_json("lead")?,
    })
}

pub(super) fn packet<R: Row>(row: &R) -> Result<PacketRecord, R::Error> {
    Ok(PacketRecord {
        job: row.column("job")?,
        id: row.column("id")?,
        label: row.column("label")?,
        dir: row.column("dir")?,
        status: row.column("status")?,
        job_hash: row.column("job_hash")?,
        fit: row.optional_json("fit")?,
        decision: row.optional_json("decision")?,
        validation_hash: row.column("validation_hash")?,
        run_id: row.column("run_id")?,
        tree: row.column("tree")?,
        branch: row.column("branch")?,
    })
}

pub(super) fn check<R: Row>(row: &R) -> Result<CheckRecord, R::Error> {
    Ok(CheckRecord {
        id: row.column("id")?,
        check_id: row.column("check_id")?,
        result: row.column("result")?,
        evidence: row.column("evidence")?,
        source: row.column("source")?,
        phase: row.column("phase")?,
        by_run: row.column("by_run")?,
        after_run: row.column("after_run")?,
        tree_hash: row.column("tree_hash")?,
        counted: row.column("counted")?,
        at: row.column("at")?,
    })
}

pub(super) fn step_up<R: Row>(row: &R) -> Result<StepUp, R::Error> {
    Ok(StepUp {
        round: row.column("round")?,
        check_id: row.column("check_id")?,
        rung: row.column("rung")?,
        told_at: row.column("told_at")?,
        taken_by: row.column("taken_by")?,
    })
}

pub(super) fn clean_step<R: Row>(row: &R) -> Result<CleanStep, R::Error> {
    Ok(CleanStep {
        step: row.column("step")?,
        position: row.column("position")?,
        status: row.column("status")?,
        purpose: row.column("purpose")?,
        runs: row.list("runs")?,
        detail: row.column("detail")?,
        added: row.column("added")?,
        removed: row.column("removed")?,
    })
}

pub(super) fn halt<R: Row>(row: &R) -> Result<OpenHalt, R::Error> {
    Ok(OpenHalt {
        id: row.column("id")?,
        code: row.column("code")?,
        message: row.column("message")?,
        raised_by_run: row.column("raised_by_run")?,
        raised_at: row.column("raised_at")?,
        cleared_at: row.column("cleared_at")?,
    })
}

pub(super) fn session<R: Row>(row: &R) -> Result<Session, R::Error> {
    Ok(Session {
        started_at: row.column("started_at")?,
        ended_at: row.column("ended_at")?,
        duration_ms: row.column("duration_ms")?,
        recorder_pid: row.column("recorder_pid")?,
        run: row.column("id")?,
        parent: row.column("parent")?,
        resumed_from: row.column("resumed_from")?,
        packet: row.column("packet")?,
        purpose: row.column("purpose")?,
        label: row.column("label")?,
        status: row.column("status")?,
        vendor: row.column("vendor")?,
        model: row.column("model")?,
        effort: row.column("effort")?,
        session_id: row.column("session_id")?,
        native_session_ids: row.list("native_session_ids")?,
        cwd: row.column("cwd")?,
        step: row.column("step")?,
        role: row.column("role")?,
        interruption: interruption(row)?,
        unread: row.column("unread")?,
    })
}

pub(super) fn message<R: Row>(row: &R) -> Result<Message, R::Error> {
    Ok(Message {
        id: row.column("id")?,
        sender: row.column("sender")?,
        in_reply_to: row.column("in_reply_to")?,
        peer: row.column("peer")?,
        body: row.column("body")?,
        sent_at: row.column("sent_at")?,
        read_at: row.column("read_at")?,
    })
}
