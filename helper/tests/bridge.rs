// Production bridge, synthetic loopback peers only. Never invokes helper main.
include!("../src/bridge.rs");
#[cfg(test)]
mod performance_tests {
    use super::*;
    #[test]
    fn idle_data_is_connection_scoped_but_start_and_partial_frames_stay_fatal() {
        let (control,_peer,_udp)=control::synthetic_idle();
        let (stream,_hold)=UnixStream::pair().unwrap();stream.set_nonblocking(true).unwrap();
        let result=request(&stream,Instant::now()+Duration::from_millis(20),Some(&control));
        assert!(matches!(result,Err(Fault::StreamIdle)));
        assert!(Fault::StreamIdle.stream_reset()&&Fault::ResendRequired.stream_reset());
        assert!(!Fault::Deadline.stream_reset()&&!Fault::Dscp.stream_reset()&&!Fault::Control.stream_reset());
        assert_eq!(Fault::StreamIdle.code(),Fault::Deadline.code());
    }
    #[test]
    fn timing_is_drained_and_validated_resend_is_still_refused() {
        let (control,_peer,udp)=control::synthetic_idle();
        let endpoints=control.endpoints().ok().unwrap();
        for _ in 0..4 {udp.send_to(b"timing",endpoints.local_timing.address()).unwrap();}
        control.sender_poll_control().ok().unwrap();
        let mut byte=[0u8];
        let pending=unsafe{libc::recv(control.synthetic_timing_fd(),byte.as_mut_ptr().cast(),1,libc::MSG_PEEK|libc::MSG_DONTWAIT)};
        assert_eq!(pending,-1);assert_eq!(io::Error::last_os_error().kind(),io::ErrorKind::WouldBlock);
        udp.send_to(&[0x80,0xd5,0,1,0,1,0,1],endpoints.local_control.address()).unwrap();
        assert!(matches!(control.sender_poll_control(),Err(Fault::ResendRequired)));
        assert!(control.sender_poll_control().is_ok());
    }
}
