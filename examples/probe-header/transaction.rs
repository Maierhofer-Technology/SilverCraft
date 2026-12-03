//! Single five-byte INQUIRY allocation. All address and data values are fixed.
use std::{io, thread, time::Duration};

pub(super) trait Transport {
    fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()>;
    fn read_status(&mut self) -> io::Result<u8>;
    fn read_bulk_packet(&mut self) -> io::Result<Vec<u8>>;
}

pub(super) struct Observation {
    pub header: [u8; 5],
    pub completion: u8,
}

fn prefix(usb: &mut impl Transport, last: u8) -> io::Result<()> {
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

pub(super) fn probe(usb: &mut impl Transport) -> io::Result<Observation> {
    prefix(usb, 0x30)?;
    prefix(usb, 0xe0)?;
    for value in [0x12, 0, 0, 0, 5, 0] {
        usb.write_register(0x0c, 0x85, &[value])?;
    }
    let ready = usb.read_status()?;
    if ready != 0x01 {
        return Err(io::Error::other(format!(
            "Expected ready status 0x01, received 0x{ready:02x}"
        )));
    }
    usb.write_register(0x04, 0x82, &[0, 0, 0, 0, 5, 0, 0, 0])?;
    let packet = usb.read_bulk_packet()?;
    // Finish a successful bulk transaction even when the returned bytes differ.
    let completion = usb.read_status()?;
    if completion != 0x00 {
        return Err(io::Error::other(format!(
            "Observed completion status 0x{completion:02x}, expected 0x00"
        )));
    }
    let expected = [0x06, 0, 0x02, 0x01, 0xb4];
    if packet.as_slice() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Completion status 0x00 with an unexpected INQUIRY header ({} bytes)",
                packet.len()
            ),
        ));
    }
    Ok(Observation {
        header: packet.try_into().expect("validated five-byte packet"),
        completion,
    })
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
        fn read_status(&mut self) -> io::Result<u8> {
            self.events.push(Event::Status);
            Ok(self.statuses.pop_front().expect("unexpected status read"))
        }
        fn read_bulk_packet(&mut self) -> io::Result<Vec<u8>> {
            self.events.push(Event::Bulk);
            Ok(self.packet.clone())
        }
    }

    #[test]
    fn matches_the_observed_prefix_and_simulated_completion_in_one_session() {
        let mut fake = Fake::new(&[1, 0], &[6, 0, 2, 1, 0xb4]);
        let observation = probe(&mut fake).unwrap();
        assert_eq!(observation.header, [6, 0, 2, 1, 0xb4]);
        assert_eq!(observation.completion, 0);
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
}
