//! Two measured INQUIRY allocations and their shared bridge transfers.
use crate::{
    inquiry::OBSERVED_HEADER,
    transport::{HIGH_RES_COMPLETION, HIGH_RES_CONTROL, Observation, Transport},
};
use std::{
    io, thread,
    time::{Duration, Instant},
};

const MAX_STATUS_READS: usize = 64;
const COMPLETION_DEADLINE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn prefix(usb: &mut impl Transport, last: u8) -> io::Result<()> {
    for value in [0xff, 0xaa, 0x55, 0x00, 0xff, 0x87, 0x78, last] {
        usb.write_register(0x0c, 0x88, &[value])?;
    }
    // Approximate the selector-to-next-write interval in the single observation.
    thread::sleep(Duration::from_millis(3));
    for value in [0x05, 0x04] {
        usb.write_register(0x0c, 0x87, &[value])?;
    }
    usb.write_register(0x0c, 0x88, &[0xff])
}

pub(crate) fn poll_completion_status(
    usb: &mut impl Transport,
    deadline: Duration,
) -> io::Result<(u8, usize, Duration)> {
    let (deadline, control) = if usb.high_resolution_active() {
        (HIGH_RES_COMPLETION, HIGH_RES_CONTROL)
    } else {
        (deadline, Duration::from_secs(1))
    };
    let started = Instant::now();
    let mut reads = 0;
    while reads < MAX_STATUS_READS {
        let remaining = deadline.saturating_sub(started.elapsed());
        // nusb converts the timeout to milliseconds. Zero can mean no deadline.
        if remaining < Duration::from_millis(1) {
            break;
        }
        reads += 1;
        let status = usb.read_status(remaining.min(control))?;
        let elapsed = started.elapsed();
        if elapsed > deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "Completion 0x{status:02x} arrived after the deadline ({reads} reads, {elapsed:?})"
                ),
            ));
        }
        if status != 0x03 {
            return Ok((status, reads, elapsed));
        }
        if reads < MAX_STATUS_READS {
            thread::sleep(POLL_INTERVAL.min(deadline.saturating_sub(elapsed)));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "Status 0x03 persisted after {reads} reads ({:?})",
            started.elapsed()
        ),
    ))
}

pub(crate) fn wait_for_completion(
    usb: &mut impl Transport,
    deadline: Duration,
) -> io::Result<(usize, Duration)> {
    let (status, reads, elapsed) = poll_completion_status(usb, deadline)?;
    if status != 0 {
        return Err(io::Error::other(format!(
            "Unexpected completion status 0x{status:02x} after {reads} reads ({elapsed:?})"
        )));
    }
    Ok((reads, elapsed))
}

fn inquiry(usb: &mut impl Transport, length: u8) -> io::Result<Observation> {
    prefix(usb, 0xe0)?;
    for value in [0x12, 0, 0, 0, length, 0] {
        usb.write_register(0x0c, 0x85, &[value])?;
    }
    let ready = usb.read_status(Duration::from_secs(1))?;
    if ready != 0x01 {
        return Err(io::Error::other(format!(
            "Expected ready status 0x01, received 0x{ready:02x}"
        )));
    }
    usb.write_register(0x04, 0x82, &[0, 0, 0, 0, length, 0, 0, 0])?;
    let packet = usb.read_bulk(usize::from(length))?;
    let header = &packet[..packet.len().min(5)];
    // Always consume completion after a successful bulk transfer, including when
    // the header is unexpected or the initial response is too short.
    let (status_reads, elapsed) = wait_for_completion(usb, COMPLETION_DEADLINE).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "Received header {header:02x?} ({} bytes of {length} requested), {e}",
                packet.len()
            ),
        )
    })?;
    if packet.len() != usize::from(length) || header != OBSERVED_HEADER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Unexpected header {header:02x?} or length {} (requested {length}, completion 0x00)",
                packet.len()
            ),
        ));
    }
    Ok(Observation {
        packet,
        status_reads,
        elapsed,
    })
}

pub(super) fn probe(usb: &mut impl Transport) -> io::Result<Observation> {
    prefix(usb, 0x30)?;
    inquiry(usb, 5)
}

/// The caller must complete a checked five-byte probe in this same claim first.
pub(super) fn extended_prefix(usb: &mut impl Transport) -> io::Result<Observation> {
    inquiry(usb, 184)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug, PartialEq)]
    enum Event {
        Write(u8, u16, Vec<u8>),
        Status,
        Bulk,
    }

    struct Fake {
        events: Vec<Event>,
        statuses: VecDeque<u8>,
        packet: Vec<u8>,
    }
    impl Fake {
        fn new(statuses: &[u8], packet: &[u8]) -> Self {
            Self {
                events: Vec::new(),
                statuses: statuses.iter().copied().collect(),
                packet: packet.to_vec(),
            }
        }
    }
    impl Transport for Fake {
        fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()> {
            self.events
                .push(Event::Write(request, register, data.to_vec()));
            Ok(())
        }
        fn read_status(&mut self, _timeout: Duration) -> io::Result<u8> {
            self.events.push(Event::Status);
            Ok(self.statuses.pop_front().expect("unexpected status read"))
        }
        fn read_bulk(&mut self, _length: usize) -> io::Result<Vec<u8>> {
            self.events.push(Event::Bulk);
            Ok(self.packet.clone())
        }
    }

    #[test]
    fn matches_the_observed_prefix_and_simulated_completion_in_one_session() {
        let mut fake = Fake::new(&[1, 0], &[6, 0, 2, 1, 0xb4]);
        let observation = probe(&mut fake).unwrap();
        assert_eq!(observation.packet, [6, 0, 2, 1, 0xb4]);
        assert_eq!(observation.status_reads, 1);
        let mut expected = Vec::new();
        for selector in [0x30, 0xe0] {
            for (reg, values) in [
                (0x88, &[0xff, 0xaa, 0x55, 0, 0xff, 0x87, 0x78, selector][..]),
                (0x87, &[5, 4]),
                (0x88, &[0xff]),
            ] {
                expected.extend(values.iter().map(|&v| Event::Write(0x0c, reg, vec![v])));
            }
        }
        expected.extend(
            [0x12, 0, 0, 0, 5, 0]
                .into_iter()
                .map(|v| Event::Write(0x0c, 0x85, vec![v])),
        );
        expected.extend([
            Event::Status,
            Event::Write(0x04, 0x82, vec![0, 0, 0, 0, 5, 0, 0, 0]),
            Event::Bulk,
            Event::Status,
        ]);
        assert_eq!(fake.events, expected);
    }

    #[test]
    fn aborts_before_bulk_unless_ready() {
        let mut fake = Fake::new(&[0x09], &[]);
        assert!(probe(&mut fake).is_err());
        assert_eq!(fake.events.len(), 29);
        assert_eq!(fake.events.last(), Some(&Event::Status));
        assert!(!fake.events.contains(&Event::Bulk));
    }

    #[test]
    fn completes_bulk_before_rejecting_unexpected_header_or_final_status() {
        for (packet, status) in [
            (&[6, 0, 2, 1, 0xb4][..], 0x09),
            (&[0; 5][..], 0),
            (&[6, 0][..], 0),
            (&[0; 6][..], 0),
        ] {
            let mut fake = Fake::new(&[1, status], packet);
            assert!(probe(&mut fake).is_err());
            assert!(fake.events.ends_with(&[Event::Bulk, Event::Status]));
            assert!(fake.statuses.is_empty());
        }
    }

    #[test]
    fn completion_busy_only_polls_status_and_preserves_returned_header_on_error() {
        let mut fake = Fake::new(&[1, 3, 3, 3, 3, 0], &OBSERVED_HEADER);
        assert_eq!(probe(&mut fake).unwrap().status_reads, 5);
        assert!(fake.events.ends_with(&[
            Event::Bulk,
            Event::Status,
            Event::Status,
            Event::Status,
            Event::Status,
            Event::Status
        ]));
        let mut stuck = vec![3; MAX_STATUS_READS + 1];
        stuck[0] = 1;
        let mut fake = Fake::new(&stuck, &[0x06, 0x00, 0x02, 0x01, 0xb4]);
        let started = Instant::now();
        let error = probe(&mut fake).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("[06, 00, 02, 01, b4]"));
        let bulk = fake.events.iter().position(|e| e == &Event::Bulk).unwrap();
        let polls = &fake.events[bulk + 1..];
        assert!(polls.iter().all(|e| e == &Event::Status));
        assert_eq!(polls.len() + fake.statuses.len(), MAX_STATUS_READS);
        // A busy runner can exhaust the deadline before the poll budget. The
        // loop stops when less than one millisecond remains for the USB read.
        assert!(
            polls.len() == MAX_STATUS_READS
                || started.elapsed() + Duration::from_millis(1) >= COMPLETION_DEADLINE
        );
        let mut fake = Fake::new(&[3; 16], &[]);
        assert_eq!(
            wait_for_completion(&mut fake, Duration::from_millis(5))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(fake.events.iter().all(|e| e == &Event::Status));
        assert!(fake.events.len() < MAX_STATUS_READS);
    }

    #[test]
    fn second_allocation_requests_184_and_rejects_truncation_after_completion() {
        let mut packet = vec![0; 184];
        packet[..5].copy_from_slice(&OBSERVED_HEADER);
        let mut fake = Fake::new(&[1, 3, 0], &packet);
        let extended = extended_prefix(&mut fake).unwrap();
        assert_eq!(extended.packet, packet);
        assert_eq!(extended.status_reads, 2);
        assert_eq!(fake.events.len(), 22);
        assert_eq!(fake.events[7], Event::Write(0x0c, 0x88, vec![0xe0]));
        assert_eq!(fake.events[15], Event::Write(0x0c, 0x85, vec![184]));
        assert!(fake.events.ends_with(&[
            Event::Status,
            Event::Write(4, 0x82, vec![0, 0, 0, 0, 184, 0, 0, 0]),
            Event::Bulk,
            Event::Status,
            Event::Status
        ]));
        let mut fake = Fake::new(&[1, 0], &packet[..183]);
        assert!(extended_prefix(&mut fake).is_err());
        assert!(fake.events.ends_with(&[Event::Bulk, Event::Status]));
    }
}
