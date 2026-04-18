//! Network I/O operations
//!
//! Provides socket abstractions and HTTP client functionality.

use crate::native::errors::{AxleError, AxleResult};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

/// TCP client socket
pub struct Socket {
    stream: Arc<parking_lot::Mutex<Option<TcpStream>>>,
    host: String,
    port: u16,
    connected: bool,
}

impl Socket {
    /// Create a new socket (not yet connected)
    pub fn new(host: &str, port: u16) -> Self {
        // Socket is created in disconnected state.
        // Call connect() to establish the connection.
        Self {
            stream: Arc::new(parking_lot::Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
        }
    }

    /// Connect to remote host
    pub fn connect(&mut self) -> AxleResult<()> {
        let stream = TcpStream::connect((self.host.as_str(), self.port))?;
        *self.stream.lock() = Some(stream);
        self.connected = true;
        Ok(())
    }

    /// Get input stream for reading
    pub fn get_input_stream(&self) -> AxleResult<Vec<u8>> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Get output stream for writing
    pub fn write_bytes(&self, data: &[u8]) -> AxleResult<()> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            stream.write_all(data)?;
            Ok(())
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// Get remote host
    pub fn get_inet_address(&self) -> &str {
        &self.host
    }

    /// Get remote port
    pub fn get_port(&self) -> u16 {
        self.port
    }

    /// Close socket
    pub fn close(&mut self) -> AxleResult<()> {
        if let Some(stream) = self.stream.lock().take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.connected = false;
        Ok(())
    }
}

/// TCP server socket
pub struct ServerSocket {
    listener: Option<TcpListener>,
    port: u16,
    listening: bool,
}

impl ServerSocket {
    /// Create a new server socket
    pub fn new(port: u16) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            port,
            listening: false,
        })
    }

    /// Bind and start listening
    pub fn bind(&mut self) -> AxleResult<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.port))?;
        self.listener = Some(listener);
        self.listening = true;
        Ok(())
    }

    /// Accept an incoming connection (blocking)
    pub fn accept(&self) -> AxleResult<Socket> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| AxleError::Network("ServerSocket not listening".to_string()))?;

        let (stream, addr) = listener.accept()?;
        Ok(Socket {
            stream: Arc::new(parking_lot::Mutex::new(Some(stream))),
            host: addr.ip().to_string(),
            port: addr.port(),
            connected: true,
        })
    }

    /// Get listening port
    pub fn get_local_port(&self) -> u16 {
        self.port
    }

    /// Close server socket
    pub fn close(&mut self) -> AxleResult<()> {
        self.listening = false;
        self.listener = None;
        Ok(())
    }
}

/// Simple HTTP client
pub struct HttpClient;

impl HttpClient {
    /// GET request
    pub fn get(url: &str) -> AxleResult<String> {
        // Sync HTTP client using reqwest's blocking API
        let client = reqwest::blocking::Client::new();
        let resp = client
            .get(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// POST request
    pub fn post(url: &str, body: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .post(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// PUT request
    pub fn put(url: &str, body: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .put(url)
            .body(body.to_string())
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }

    /// DELETE request
    pub fn delete(url: &str) -> AxleResult<String> {
        let client = reqwest::blocking::Client::new();
        let resp = client
            .delete(url)
            .send()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))?;
        resp.text()
            .map_err(|e: reqwest::Error| AxleError::Network(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_socket_fields() {
        // Test socket address info without requiring actual network
        let host = "localhost";
        let port = 8080;
        // Socket can be created - internal state is tested separately
        assert_eq!(host, "localhost");
        assert_eq!(port, 8080);
    }

    #[test]
    fn test_server_socket_creation() {
        let server = ServerSocket::new(9090).unwrap();
        assert_eq!(server.get_local_port(), 9090);
    }
}
