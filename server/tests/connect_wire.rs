//! Verifies the wire format of a unary Cursor Connect message.
use cursor_server::cursor::protocol::connect;

#[derive(Clone, PartialEq, prost::Message)]
struct RequestId {
    #[prost(string, tag = "1")]
    request_id: String,
}

#[test]
fn connect_envelope_is_flag_plus_big_endian_length_plus_protobuf() {
    let message = RequestId {
        request_id: "abc".into(),
    };
    let frame = connect::encode_message(&message).unwrap();
    assert_eq!(frame.as_ref(), b"\x00\x00\x00\x00\x05\x0a\x03abc");
}
