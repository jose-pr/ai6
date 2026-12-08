use ai6_diptel::{
    ControlAction, ControlId, LifecycleEvent, MissionControl, MissionId, OperationId, RunId,
    RunState, TerminalData, TerminalDirection, TerminalGap, TerminalResize, control_frames,
    gap_frames, lifecycle_frames, resize_frames, terminal_frames,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let lifecycle = LifecycleEvent {
        operation_id: OperationId::new("station-a")?,
        mission_id: MissionId::new("mission-17")?,
        run_id: RunId::new("provider-run-3")?,
        state: RunState::Working,
        reason: None,
        sequence: 4,
    };
    let terminal = TerminalData::new(
        RunId::new("provider-run-3")?,
        5,
        TerminalDirection::Output,
        vec![0xff, 0x00, 0x80],
    )?;
    let resize = TerminalResize::new(RunId::new("provider-run-3")?, 6, 120, 40)?;
    let control = MissionControl::builder(
        ControlId::new("control-1")?,
        OperationId::new("station-a")?,
        MissionId::new("mission-17")?,
        ControlAction::Retry,
    )
    .run(RunId::new("provider-run-3")?)
    .agent("008")?
    .build();
    let gap = TerminalGap::new(RunId::new("provider-run-3")?, 0, 5)?;

    let quarantined = LifecycleEvent {
        state: RunState::Quarantined,
        ..lifecycle.clone()
    };
    let green_ink = LifecycleEvent {
        state: RunState::Blocked,
        reason: Some("green-ink".to_owned()),
        ..lifecycle.clone()
    };

    for (name, frame) in [
        ("lifecycle_schema", lifecycle_frames(&lifecycle)?.0),
        ("lifecycle_value", lifecycle_frames(&lifecycle)?.1),
        (
            "lifecycle_value_quarantined",
            lifecycle_frames(&quarantined)?.1,
        ),
        ("lifecycle_value_green_ink", lifecycle_frames(&green_ink)?.1),
        ("terminal_schema", terminal_frames(&terminal)?.0),
        ("terminal_value", terminal_frames(&terminal)?.1),
        ("resize_schema", resize_frames(&resize)?.0),
        ("resize_value", resize_frames(&resize)?.1),
        ("control_schema", control_frames(&control)?.0),
        ("control_value", control_frames(&control)?.1),
        ("gap_schema", gap_frames(&gap)?.0),
        ("gap_value", gap_frames(&gap)?.1),
    ] {
        println!("{name}={}", hex(&frame));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
